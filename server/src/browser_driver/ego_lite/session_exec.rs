//! `ego-browser nodejs --session` 子进程会话执行器（命令发送、响应解析、超时与重试）。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 全局 session 序号：保证同一进程内并发创建的 driver 得到不同的 session id，
/// 避免它们共享 bridge 实例而抢同一个 tab（时间戳毫秒+pid 在并发时可能相同）。
static SESSION_SEQ: AtomicU64 = AtomicU64::new(0);
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;

#[cfg(test)]
#[path = "tests_session_exec.rs"]
mod tests_session_exec;

/// 编译期内联的 EgoLite 桥接器脚本
pub const BRIDGE_SCRIPT: &str = include_str!("../../../shared/js/ego_lite_bridge.mjs");

/// EgoLite 采集语义命令依赖的共享页面探针（与 Electron  app 内置探针同源）。
/// 桥接器通过 `probes` 注入这些脚本，经 `page.evaluate()` 在目标页执行。
mod probes {
    pub const STAGE1_COLLECT: &str = include_str!("../../../shared/js/stage1_collect.js");
    pub const STAGE1_SCROLL: &str = include_str!("../../../shared/js/stage1_scroll.js");
    pub const SCROLL_STATE: &str = include_str!("../../../shared/js/scroll_state.js");
    pub const SCROLL_RESTORE: &str = include_str!("../../../shared/js/scroll_restore.js");
    pub const MAOZI_PANEL_EXTRACT: &str = include_str!("../../../shared/js/maozi_panel_extract.js");
    pub const MAOZI_PDP_PANEL: &str = include_str!("../../../shared/js/maozi_pdp_panel.js");
    pub const OZON_LIST_API: &str = include_str!("../../../shared/js/ozon_list_api.js");
    pub const EXTRACT_DETAIL: &str = include_str!("../../../shared/js/extract_detail.js");
    pub const PDD_EXTRACT_DETAIL: &str = include_str!("../../../shared/js/pdd_extract_detail.js");
    pub const PDD_IMAGE_SEARCH: &str = include_str!("../../../shared/js/pdd_image_search.js");
    pub const PDD_CHECK_LOGIN: &str = include_str!("../../../shared/js/pdd_check_login.js");
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRequest {
    pub id: u64,
    pub cmd: String,
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub error: Option<String>,
}

/// 底层传输抽象（真实子进程 stdio 或单测 Mock）
#[async_trait]
pub trait SessionTransport: Send + Sync {
    async fn send_and_recv(&self, req: &SessionRequest) -> Result<SessionResponse>;
    async fn restart(&self) -> Result<()>;
    async fn close(&self) -> Result<()>;
}

/// 真实 `ego-browser nodejs --session` 子进程传输。
///
/// 重要：ego-browser 的 `--session` 语义与 Electron 常驻进程完全不同：
/// - 每条命令是**一次独立进程**，脚本执行完进程即退出（因此不能照搬 Electron 的
///   stdio 常驻 + readline 循环，那会导致 stdin 后续行读不到 → EOF）；
/// - session id 让 `globalThis` 状态**跨调用持久化**（桥接器实例、已打开的页面得以复用）；
/// - 脚本经 stdin 注入；所有输出走 **stderr**（stdout 恒为空），末尾还会追加最后表达式值。
///
/// 因此每条命令：启动一次进程 → stdin 注入「桥接器(幂等) + 单条命令」脚本 → 从 stderr
/// 读取带前缀的响应行 → 解析。业务错误也以响应行返回，由上层 [`SessionExecutor`] 处理。
pub struct StdioSessionTransport {
    bin: String,
    profile_id: String,
    /// taskSpace 的名字（固定、按用途区分）。多个 driver 可用同一 space，
    /// 在 space 内各自 newPage 得到独立 tab——实现「一个 space 多 tab」。
    /// 绝不复用用户日常浏览器 space（配置名以 ai-product-tool- 前缀隔离）。
    space_name: String,
    /// 唯一的 session 标识（构造时生成一次）。仅用于 `--session` 隔离 runtime，
    /// 不同 driver 各自独立 globalThis/bridge 实例，避免并发任务抢同一个 tab。
    run_id: String,
    /// restart 后递增，附加到 run id 以获得一个全新的空 runtime（清除卡死的旧状态）。
    generation: Mutex<u32>,
}

impl StdioSessionTransport {
    pub fn new(
        bin: impl Into<String>,
        space_name: impl Into<String>,
        profile_id: impl Into<String>,
    ) -> Self {
        // 固定 space 名：清洗为 SDK 合法名（小写字母数字与连字符），不含时间戳/pid。
        // 同一用途的所有 driver 共享这个 space，在 space 内各自 newPage 得到独立 tab。
        let space_name: String = space_name
            .into()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let space_name = space_name.trim_matches('-').to_string();
        let space_name = if space_name.is_empty() {
            "apt".to_string()
        } else {
            space_name
        };
        let space_name: String = space_name.chars().take(50).collect();

        // 唯一 session id：用于 `--session` 隔离 runtime（不同 driver 各自独立 bridge）。
        // 含时间戳（毫秒）+ 进程 id，避免并发任务共享 bridge 抢同一个 tab。
        let run_id = format!(
            "{}-{}-{}-{}",
            space_name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
            std::process::id(),
            SESSION_SEQ.fetch_add(1, Ordering::SeqCst)
        );
        Self {
            bin: bin.into(),
            profile_id: profile_id.into(),
            space_name,
            run_id,
            generation: Mutex::new(0),
        }
    }

    /// ego-browser `--session` id（Node runtime 跨命令持久化）：用本次任务的唯一 run_id，
    /// restart 后追加代数后缀以获得全新空 runtime。
    async fn session_id(&self) -> String {
        let gen = *self.generation.lock().await;
        let suffix = if gen == 0 {
            String::new()
        } else {
            format!("-r{gen}")
        };
        let max = 64usize;
        let keep = max.saturating_sub(suffix.len());
        let truncated: String = self.run_id.chars().take(keep).collect();
        format!("{truncated}{suffix}")
    }

    /// 构造单条命令脚本：桥接器（去 ESM export、顶层 const→var 保证 session 内可重复声明）
    /// + 执行 dispatch 并把 JSON 响应写到 stderr 带唯一前缀；末尾 undefined 抑制额外输出。
    fn build_script(req: &SessionRequest, space_name: &str, profile_id: &str) -> String {
        // 桥接器是 ESM 模块（含 `export`），stdin 脚本环境不支持，需剥离 export；
        // 顶层 `const SUPPORTED_COMMANDS` 在持久化 session 里重复声明会报错，改 var。
        let bridge = BRIDGE_SCRIPT
            .replace("export const ", "var ")
            .replace("export function ", "function ");
        let req_json = serde_json::to_string(req).unwrap_or_else(|_| "{}".to_string());
        let space_esc = escape_js_string(space_name);
        let profile_esc = escape_js_string(profile_id);
        // 共享探针注入：桥接器 collect_once/scroll_once/enrich_maozi_panel/source_* /pdd_*
        // 依赖 probes[name] 脚本；缺失时会回退到不存在的 window.__APT_*__ 全局 → 静默 0 结果。
        let probes_json = serde_json::json!({
            "stage1_collect": probes::STAGE1_COLLECT,
            "stage1_scroll": probes::STAGE1_SCROLL,
            "scroll_state": probes::SCROLL_STATE,
            "scroll_restore": probes::SCROLL_RESTORE,
            "maozi_panel_extract": probes::MAOZI_PANEL_EXTRACT,
            "maozi_pdp_panel": probes::MAOZI_PDP_PANEL,
            // 搜前面板只要规格，不对每个候选的子 SKU 额外发请求。
            "pdp_sellers": (req.cmd == "pdp_panel_batch").then_some(crate::enrichment_probes::OZON_SELLER_OFFERS_JS),
            "sku_specs": (req.cmd == "pdp_panel_batch").then(|| {
                crate::enrichment_probes::OZON_PDP_STRUCT_JS.replace("const specsOnly = false;", "const specsOnly = true;")
            }),
            "ozon_list_api": probes::OZON_LIST_API,
            "extract_detail": probes::EXTRACT_DETAIL,
            "pdd_extract_detail": probes::PDD_EXTRACT_DETAIL,
            "pdd_image_search": probes::PDD_IMAGE_SEARCH,
            "pdd_check_login": probes::PDD_CHECK_LOGIN,
        })
        .to_string();
        // 必须用**顶层 await**，不能用 IIFE：ego-browser 只等待顶层 await 的 Promise，
        // IIFE 返回的 Promise 无人 await，进程会在同步语句执行完就退出，异步 dispatch 被杀 → EOF。
        format!(
            "globalThis.__APT_SKIP_AUTO_INIT__ = true;\n\
            {bridge}\n\
            if (!globalThis.__APT_BRIDGE__) {{\n\
              globalThis.__APT_BRIDGE__ = createAptBridge(globalThis, {{\n\
                spaceName: \"{space_esc}\",\n\
                profileId: \"{profile_esc}\" || undefined\n\
              }});\n\
            }}\n\
            // 每条命令都主动补齐探针：session 中 bridge 可能早于探针注入被创建，
            // 或其闭包 probes 为空（实测 probeKeys=[] 导致 collect_once 返回 0）。
            globalThis.__APT_BRIDGE__.setProbes({probes_json});\n\
            var __req = {req_json};\n\
            try {{\n\
              var __result = await globalThis.__APT_BRIDGE__.dispatch(__req.cmd, __req.args || {{}});\n\
              process.stderr.write(\"__APT_RESP__\" + JSON.stringify({{ id: __req.id, ok: true, result: __result ?? null }}) + \"\\n\");\n\
            }} catch (__err) {{\n\
              process.stderr.write(\"__APT_RESP__\" + JSON.stringify({{ id: __req.id, ok: false, error: String(__err && __err.message || __err) }}) + \"\\n\");\n\
            }}\n"
        )
    }

    /// 启动一次进程执行脚本，从 stderr 读回带前缀的响应行。
    async fn run_once(&self, script: &str) -> Result<SessionResponse> {
        let session_id = self.session_id().await;
        let mut child = Command::new(&self.bin)
            .args(["nodejs", "--session", &session_id])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("启动 {} nodejs --session 失败: {e}", self.bin))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("无法获取 ego-browser stdin"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("无法获取 ego-browser stderr"))?;

        stdin.write_all(script.as_bytes()).await?;
        stdin.shutdown().await?; // 关闭 stdin → 触发脚本执行
        drop(stdin);

        // 逐行读 stderr，过滤带唯一前缀的响应行；忽略末尾表达式值与调试输出。
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        let mut last_err_line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim_end();
            if let Some(payload) = trimmed.strip_prefix("__APT_RESP__") {
                let resp: SessionResponse = serde_json::from_str(payload)
                    .map_err(|e| anyhow!("解析 ego-browser 响应失败: {e}; raw={payload}"))?;
                let _ = child.wait().await;
                return Ok(resp);
            }
            // 记录最后的错误行用于诊断（EGO_DEADLINE / SDK 报错等）
            if !trimmed.is_empty() && trimmed != "true" && trimmed != "undefined" {
                last_err_line = trimmed.to_string();
            }
        }
        let status = child.wait().await.ok();
        Err(anyhow!(
            "ego-browser 会话未返回响应（EOF，进程状态 {:?}）{}",
            status,
            if last_err_line.is_empty() {
                String::new()
            } else {
                format!("；最后输出: {last_err_line}")
            }
        ))
    }
}

/// 转义 JS 双引号字符串（配置值可能含引号/反斜杠）。
fn escape_js_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

#[async_trait]
impl SessionTransport for StdioSessionTransport {
    async fn send_and_recv(&self, req: &SessionRequest) -> Result<SessionResponse> {
        // 用本次任务的唯一 run_id 作为浏览器 space 名：每次采集创建全新独立 space，
        // 不复用/接管用户日常浏览器 space（避免归属冲突与干扰）。
        let script = Self::build_script(req, &self.space_name, &self.profile_id);
        self.run_once(&script).await
    }

    async fn restart(&self) -> Result<()> {
        // 1) 先在旧 session 下发送 reset 命令：清空桥接器缓存的 space 与 pages，
        //    避免新 session 复用失效的 taskSpace 导致 "页面槽位不支持 evaluate()"。
        let reset_req = SessionRequest {
            id: 0,
            cmd: "reset".to_string(),
            args: serde_json::json!({}),
        };
        let script = Self::build_script(&reset_req, &self.space_name, &self.profile_id);
        let _ = tokio::time::timeout(Duration::from_secs(3), self.run_once(&script)).await;

        // 2) 再尽力关闭当前挂死的 Ozon 页面（兜底，reset 已包含 closePage）。
        let close_req = SessionRequest {
            id: 0,
            cmd: "close_window".to_string(),
            args: serde_json::json!({}),
        };
        let script = Self::build_script(&close_req, &self.space_name, &self.profile_id);
        let _ = tokio::time::timeout(Duration::from_secs(3), self.run_once(&script)).await;

        // 3) 递增代数 → 新 session id → 全新空 runtime，避免复用卡死的旧状态。
        let mut gen = self.generation.lock().await;
        *gen = gen.wrapping_add(1);
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        // 任务结束：发一条 finish_space 命令让 SDK 关闭本次专用 space 的全部页面，
        // 避免独立 space 累积。失败不阻断（space 会随浏览器会话自然回收）。
        let req = SessionRequest {
            id: 0,
            cmd: "finish_space".to_string(),
            args: serde_json::json!({}),
        };
        let script = Self::build_script(&req, &self.space_name, &self.profile_id);
        let _ = self.run_once(&script).await;
        let mut gen = self.generation.lock().await;
        *gen = 0;
        Ok(())
    }
}

/// 会话命令执行器（封装超时、重试与错误映射）
pub struct SessionExecutor {
    transport: Arc<dyn SessionTransport>,
    timeout: Duration,
    max_retries: usize,
    seq: AtomicU64,
}

impl SessionExecutor {
    pub fn new(transport: Arc<dyn SessionTransport>, timeout_ms: u64) -> Self {
        Self {
            transport,
            timeout: Duration::from_millis(timeout_ms.max(100)),
            max_retries: 1,
            seq: AtomicU64::new(1),
        }
    }

    pub fn with_retries(mut self, max_retries: usize) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub async fn exec(&self, cmd: &str, args: Value) -> Result<Value> {
        let mut last_err = None;
        for attempt in 0..=self.max_retries {
            let id = self.seq.fetch_add(1, Ordering::SeqCst);
            let req = SessionRequest {
                id,
                cmd: cmd.to_string(),
                args: args.clone(),
            };

            let fut = self.transport.send_and_recv(&req);
            match tokio::time::timeout(self.timeout, fut).await {
                Err(_) => {
                    last_err = Some(anyhow!(
                        "EgoLite 命令 {cmd} 超时（{}ms）",
                        self.timeout.as_millis()
                    ));
                }
                Ok(Err(e)) => {
                    last_err = Some(e);
                }
                Ok(Ok(resp)) => {
                    if resp.ok {
                        return Ok(resp.result);
                    }
                    let err_msg = resp
                        .error
                        .unwrap_or_else(|| "EgoLite 命令返回未知错误".to_string());
                    // 业务错误不盲目重试，直接返回
                    return Err(anyhow!("EgoLite 命令 {cmd} 失败: {err_msg}"));
                }
            }

            if attempt < self.max_retries {
                let _ = self.transport.restart().await;
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("EgoLite 命令 {cmd} 执行失败")))
    }

    pub async fn restart(&self) -> Result<()> {
        self.transport.restart().await
    }

    pub async fn close(&self) -> Result<()> {
        self.transport.close().await
    }
}

pub fn build_default_executor(
    space_name: &str,
    profile_id: &str,
    timeout_ms: u64,
) -> SessionExecutor {
    let transport = Arc::new(StdioSessionTransport::new(
        "ego-browser",
        space_name,
        profile_id,
    ));
    SessionExecutor::new(transport, timeout_ms)
}

pub fn empty_args() -> Value {
    json!({})
}
