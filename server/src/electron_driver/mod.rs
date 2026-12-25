//! Electron 驱动层：通过 JSON-RPC over stdio 与 Electron 应用通信，驱动采集窗口。
//!
//! 设计要点（对齐《毛子ERP选品任务技术分析报告》）：
//! - 启动 Electron 应用作为子进程，通过 stdin/stdout 进行 JSON-RPC 通信。
//! - Electron 应用负责窗口管理、插件加载、反检测注入、Cookie 注入等。
//! - Rust 后端发送采集指令（open/collect_once/scroll_once/enrich_maozi_panel/get_cookies/close）。
//! - 任务结束后关闭 Electron 进程并清理资源。
//!
//! 与 CDP Chrome 方案的对比：
//! - CDP Chrome：直接通过 Chrome DevTools Protocol 控制本机 Chrome，依赖 tokio-tungstenite。
//! - Electron：通过 JSON-RPC over stdio 控制 Electron 应用，依赖 tokio::process::Command。
//! - 两者共享 Collector trait，可在配置中切换。

mod launch;
mod platform;

use launch::{
    apply_proxy_args, resolve_launch_command, spawn_and_verify, spawn_stderr_drain,
    spawn_stdout_reader,
};
use platform::monitor_process_resources;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{oneshot, Mutex};
use tokio::time::timeout;

/// JSON-RPC 请求 ID 生成器（原子递增）。
static RPC_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// 主动关闭意图：kill() 关 stdin 前置 true，stdout reader 据此把 EOF 判为 graceful。
/// 进程级而非实例级：rebind() 的 mem::take 会整体替换 DriverIo，实例字段会被清零；
/// 60s 窗口重建自愈走的正是这条路径，进程级标志才不会在重建时丢失语义。
static SHUTDOWN_INTENT: AtomicBool = AtomicBool::new(false);

/// Electron 会话批次号：每次 launch 递增，把同一次启动 / 退出的埋点串成一组。
static ELECTRON_BATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Electron stdout 单行的安全阈值。
/// 毛子 ERP 插件在某些页面可能把超大对象（如整个 window.pb / DOM 树）序列化后回传，
/// 直接 `serde_json::from_str::<Value>` 会因递归过深或字符串过长导致工作线程栈溢出。
/// 历史：2MB/12 → 1MB/8 → 256KB/6。Electron 模式下工作线程栈溢出仍偶发，
/// 进一步收紧响应大小与嵌套深度。Ozon 正常列表页/面板数据深度通常 ≤4，
/// 6 层保留余量的同时显著降低 serde_json 自身递归消耗的工作线程栈空间。
const MAX_RPC_LINE_LEN: usize = 256 * 1024; // 256KB
const MAX_RPC_JSON_DEPTH: usize = 6;

/// 快速估计 JSON 字符串的嵌套深度（不真正解析），用于前置过滤超深响应。
fn json_depth_estimate(s: &str) -> usize {
    let mut max_depth = 0usize;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    for c in s.chars() {
        if in_string {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_string = false;
            }
        } else {
            match c {
                '{' | '[' => {
                    depth += 1;
                    if depth > max_depth {
                        max_depth = depth;
                    }
                }
                '}' | ']' => {
                    if depth > 0 {
                        depth -= 1;
                    }
                }
                '"' => in_string = true,
                _ => {}
            }
        }
    }
    max_depth
}

/// 安全解析 Electron 返回的 JSON 字符串。
/// 使用专用大栈线程（128MB）执行解析，即使发生栈溢出也仅影响该线程，不会导致主进程崩溃。
/// 1. 前置深度过滤（json_depth_estimate），超深 JSON 不进入解析。
/// 2. 在专用大栈线程中执行 serde_json::from_str，隔离栈溢出风险。
pub(crate) fn safe_parse_json(line: &str) -> Result<Value, String> {
    // 1. 长度前置过滤：超长字符串即使深度合格也不解析，避免 serde_json 消耗过多栈/内存。
    if line.len() > MAX_RPC_LINE_LEN {
        return Err(format!(
            "响应长度 {} 超过阈值 {}，跳过解析以防栈溢出",
            line.len(),
            MAX_RPC_LINE_LEN
        ));
    }
    // 2. 深度前置过滤：避免 serde_json 自身递归解析极深 JSON 时栈溢出。
    let est_depth = json_depth_estimate(line);
    if est_depth > MAX_RPC_JSON_DEPTH {
        return Err(format!(
            "估计深度 {} 超过阈值 {}，跳过解析以防栈溢出",
            est_depth, MAX_RPC_JSON_DEPTH
        ));
    }
    // 3. 在专用大栈线程中执行解析，隔离栈溢出风险。
    let line_owned = line.to_string();
    let handle = std::thread::Builder::new()
        .stack_size(128 * 1024 * 1024) // 128MB 栈空间
        .name("electron-json-parser".to_string())
        .spawn(move || serde_json::from_str::<Value>(&line_owned));

    match handle {
        Ok(h) => match h.join() {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(format!("JSON 解析错误: {}", e)),
            Err(_) => Err("JSON 解析线程 panic（可能是栈溢出）".to_string()),
        },
        Err(e) => Err(format!("无法创建 JSON 解析线程: {}", e)),
    }
}

/// 驱动内部的可替换 I/O 状态（子进程 + stdin + 等待槽）。
///
/// 独立成结构体是为了支持「会话重启原地换连接」：`rebind` 用新进程的 I/O
/// 整体替换旧 I/O，而对外的 `Arc<ElectronDriver>` 句柄保持不变，
/// 已持有该句柄的 1688 / 拼多多采集器无需重新绑定。
#[derive(Default)]
struct DriverIo {
    /// Electron 子进程。
    child: Option<Child>,
    /// stdin 写入端（发送 JSON-RPC 请求）。用 Arc<Mutex> 包裹，使写入持锁时间最小化。
    stdin: Option<Arc<Mutex<ChildStdin>>>,
    /// 待响应的请求通道（id -> oneshot sender）。
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
}

/// Electron 驱动：持有 Electron 子进程和 stdio 通信通道。
///
/// 并发契约（重要）：所有方法都是 `&self`，驱动本身可被 `Arc<ElectronDriver>` 共享，
/// **外层不要再套 `Mutex`**。内部临界区都只包住「取句柄 / 写一行请求 / 插槽」这类微秒级操作，
/// 等待 RPC 响应期间一律不持锁。
///
/// 历史坑：早先 stdin 是裸字段、RPC 方法取 `&mut self`，调用方必须持
/// `Arc<Mutex<ElectronDriver>>` 才调得动；而 `source_navigate` 要等
/// `did-finish-load`（数秒到数十秒），整段等待都在这把锁内，
/// 于是 1688 与拼多多两条货源通道被彻底串行化。
pub struct ElectronDriver {
    io: Arc<Mutex<DriverIo>>,
}

impl ElectronDriver {
    /// 启动 Electron 应用子进程。
    ///
    /// `electron_app_path`：Electron 应用目录（包含 package.json）或打包后的 .app 路径。
    /// `stdio_mode`：是否以 stdio 模式运行（隐藏窗口，纯命令行控制）。
    pub async fn launch(electron_app_path: &str, stdio_mode: bool) -> Result<Self> {
        let exec_path = PathBuf::from(electron_app_path);
        let mut cmd = resolve_launch_command(&exec_path, electron_app_path).await?;

        apply_proxy_args(&mut cmd);

        // 从 WorkBuddy 等 Electron 终端派生的 CLI（如 backfill-follow）处于
        // 宿主沙箱内，Chromium 无法初始化自身 sandbox（"sandbox initialization
        // failed: Operation not permitted"，GPU/网络进程 exit_code=6 连环崩溃）。
        // 检测宿主环境污染痕迹（ELECTRON_RUN_AS_NODE 只在这类终端里出现），
        // 补 --no-sandbox --disable-gpu；正常 Tauri 打包路径无此变量，不受影响。
        if std::env::var_os("ELECTRON_RUN_AS_NODE").is_some() {
            log::info!("[Electron] 检测到宿主 Electron 终端环境，追加 --no-sandbox --disable-gpu");
            cmd.arg("--no-sandbox").arg("--disable-gpu");
        }

        // stdio 模式：隐藏窗口，纯命令行控制
        if stdio_mode {
            cmd.arg("--stdio");
        }

        let mut child = spawn_and_verify(&mut cmd, electron_app_path).await?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("无法获取 Electron stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("无法获取 Electron stdout"))?;

        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_drain(stderr);
        }

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        // 新会话先清掉上一次 kill 留下的主动关闭标志，避免污染本次 EOF 分级。
        SHUTDOWN_INTENT.store(false, Ordering::SeqCst);
        let pid = child.id().unwrap_or(0);
        let batch_id = ELECTRON_BATCH_COUNTER.fetch_add(1, Ordering::SeqCst);
        spawn_stdout_reader(
            BufReader::new(stdout),
            pending.clone(),
            &SHUTDOWN_INTENT,
            pid,
            batch_id,
        );

        log::info!("[Electron] 应用启动成功，PID: {:?}", child.id());
        if let Some(pid) = child.id() {
            monitor_process_resources(pid);
        }

        Ok(Self {
            io: Arc::new(Mutex::new(DriverIo {
                child: Some(child),
                stdin: Some(Arc::new(Mutex::new(stdin))),
                pending,
            })),
        })
    }

    /// 用新进程的 I/O 原地替换当前连接（会话重启后复用同一 `Arc<ElectronDriver>` 句柄）。
    ///
    /// 调用方应先 `kill()` 旧连接；本方法只负责把句柄指向新子进程的管道与等待槽。
    /// 旧 `pending` 里的等待者随旧 reader task 一起废弃（旧进程已退出，本就收不到响应）。
    pub async fn rebind(&self, new: ElectronDriver) {
        // 从新驱动里「搬空」I/O：mem::take 后新驱动的 Drop 不会误杀刚接管的子进程。
        let mut new_guard = new.io.lock().await;
        let taken = std::mem::take(&mut *new_guard);
        drop(new_guard);
        *self.io.lock().await = taken;
        log::info!("[Electron] 驱动连接已原地替换为新进程");
    }

    /// 测试专用：用任意子进程的 stdio 构造驱动，用于验证 RPC 并发行为。
    ///
    /// 生产路径请用 `launch`；本构造不启动 Electron，也不做健康检查。
    #[cfg(test)]
    pub(crate) async fn from_stdio_command(mut cmd: tokio::process::Command) -> Result<Self> {
        use std::process::Stdio;

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| anyhow!("启动测试子进程失败: {}", e))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("测试子进程无 stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("测试子进程无 stdout"))?;

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pid = child.id().unwrap_or(0);
        let batch_id = ELECTRON_BATCH_COUNTER.fetch_add(1, Ordering::SeqCst);
        spawn_stdout_reader(
            BufReader::new(stdout),
            pending.clone(),
            &SHUTDOWN_INTENT,
            pid,
            batch_id,
        );

        Ok(Self {
            io: Arc::new(Mutex::new(DriverIo {
                child: Some(child),
                stdin: Some(Arc::new(Mutex::new(stdin))),
                pending,
            })),
        })
    }

    /// 发送 JSON-RPC 请求并等待响应。
    /// 底层 RPC 调用（默认 30s 超时），供绝大多数短耗时指令使用。
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_with_timeout(method, params, 30).await
    }

    /// 底层 RPC 调用，超时时间（秒）可自定义。
    ///
    /// 关键：毛子 ERP 登录（`maozi_login`）的处理器实际耗时为
    /// `loadUrlWithResult`(30s) + 表单交互 + 轮询(`maxWait`)，常达 60~95s。
    /// 该调用必须使用**大于处理器最大运行时**的超时，否则 Rust 侧提前超时
    /// 返回 Err → 调用方 `driver.kill()` → 子进程 stdin 被关闭 → Electron 在登录
    /// 中途被销毁 → `before-quit` 对已销毁窗口调 `.close()` 抛异常 → 进程崩溃（退出码 1）。
    ///
    /// 并发：本方法只拿 `&self`，请求写入后立即释放 stdin 锁，
    /// 等待响应期间不阻塞其它窗口的 RPC（1688 / 拼多多并行采集依赖这一点）。
    async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout_secs: u64,
    ) -> Result<Value> {
        let id = RPC_ID_COUNTER.fetch_add(1, Ordering::SeqCst);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        // 取当前连接的 stdin / pending 句柄后立刻释放 io 锁：
        // 后续写管道与等响应都在锁外进行，多窗口 RPC 因此互不阻塞。
        let (stdin, pending) = {
            let io = self.io.lock().await;
            (io.stdin.clone(), io.pending.clone())
        };

        // 创建 oneshot 通道等待响应
        let (tx, rx) = oneshot::channel();
        {
            let mut slots = pending.lock().await;
            slots.insert(id, tx);
        }

        // 写入失败时立即移除 pending，避免无意义等待。
        let request_str = serde_json::to_string(&request)? + "\n";
        let stdin = match stdin {
            Some(s) => s,
            None => {
                pending.lock().await.remove(&id);
                return Err(anyhow!("Electron stdin 已关闭"));
            }
        };
        let write_result = {
            // 仅在写入这一行请求时持锁：pipe 写入是微秒级，
            // 不允许把「等响应」的时间算进临界区。
            let mut guard = stdin.lock().await;
            match guard.write_all(request_str.as_bytes()).await {
                Ok(()) => guard
                    .flush()
                    .await
                    .map_err(|e| anyhow!("刷新 Electron stdin 失败: {}", e)),
                Err(e) => Err(anyhow!("写入 Electron stdin 失败: {}", e)),
            }
        };
        if let Err(e) = write_result {
            pending.lock().await.remove(&id);
            return Err(e);
        }

        // 等待响应（自定义超时）
        match timeout(Duration::from_secs(timeout_secs), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(anyhow!("等待 Electron 响应时通道关闭")),
            Err(_) => {
                // 超时：清理 pending
                let mut slots = pending.lock().await;
                slots.remove(&id);
                Err(anyhow!("等待 Electron 响应超时（{}s）", timeout_secs))
            }
        }
    }

    /// 打开采集窗口并导航到目标 URL。
    pub async fn open(&self, url: &str, cookie: &str) -> Result<Value> {
        self.call("open", json!({ "url": url, "cookie": cookie }))
            .await
    }

    /// 执行一次采集（提取当前 DOM 中的商品卡片）。
    pub async fn collect_once(&self) -> Result<Value> {
        self.call("collect_once", Value::Null).await
    }

    /// 执行一次滚动。
    pub async fn scroll_once(&self) -> Result<Value> {
        self.call("scroll_once", Value::Null).await
    }

    /// 通过原生鼠标滚轮输入滚动（Electron `webContents.sendInputEvent`）。
    pub async fn scroll_wheel(&self, delta_y: f64) -> Result<Value> {
        self.call("scroll_wheel", json!({ "deltaY": delta_y }))
            .await
    }

    /// 尝试从插件面板补全尺寸/重量数据。
    pub async fn enrich_maozi_panel(&self) -> Result<Value> {
        self.call("enrich_maozi_panel", Value::Null).await
    }

    /// 获取当前 session 的 Cookie。
    pub async fn get_cookies(&self) -> Result<Value> {
        self.call("get_cookies", Value::Null).await
    }

    /// 关闭采集窗口。
    pub async fn close_window(&self) -> Result<Value> {
        self.call("close", Value::Null).await
    }

    /// 健康检查（ping）。
    pub async fn ping(&self) -> Result<Value> {
        self.call("ping", Value::Null).await
    }

    /// 在主采集窗口执行任意 JS 脚本并返回其结果（等价 CDP `page.evaluate`）。
    ///
    /// 用于素材增强（`run_probe`）等需要直接读取 Ozon 页面 DOM/JS 状态的场景。
    /// Phase 2：CDP 路径已删除，仅 Electron 支持；脚本在 `collectWindow` 中执行，
    /// 结果经 JSON 序列化返回（规避 structured clone 限制）。
    pub async fn evaluate(&self, script: &str) -> Result<Value> {
        let resp = self.call("evaluate", json!({ "script": script })).await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("evaluate 失败: {}", err));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// 毛子 ERP 自动登录。
    ///
    /// 超时须大于处理器最大运行时（loadUrlWithResult 30s + 表单交互 + 轮询 maxWait），
    /// 否则 Rust 侧提前超时 → kill 子进程 → Electron 在登录中途崩溃（详见 `call_with_timeout`）。
    pub async fn maozi_login(&self, phone: &str, password: &str, max_wait: u64) -> Result<Value> {
        let timeout = max_wait + 60;
        self.call_with_timeout(
            "maozi_login",
            json!({ "phone": phone, "password": password, "maxWait": max_wait }),
            timeout,
        )
        .await
    }

    /// 打开 1688 货源窗口。
    pub async fn source_open(&self, cookie: &str) -> Result<Value> {
        let resp = self
            .call("source_open", json!({ "cookie": cookie }))
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("source_open 失败: {}", err));
        }
        Ok(resp)
    }

    /// 1688 导航到指定 URL。
    pub async fn source_navigate(&self, url: &str) -> Result<Value> {
        let resp = self.call("source_navigate", json!({ "url": url })).await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("source_navigate 失败: {}", err));
        }
        Ok(resp)
    }

    /// 1688 执行 JS。
    pub async fn source_evaluate(&self, script: &str) -> Result<Value> {
        let resp = self
            .call("source_evaluate", json!({ "script": script }))
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("source_evaluate 失败: {}", err));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// 打开拼多多货源窗口（独立 session，与 1688 隔离）。
    ///
    /// `cookie` 可为空：拼多多默认依赖 Electron 持久化 session，不强制后台配凭据。
    pub async fn pdd_source_open(&self, cookie: &str) -> Result<Value> {
        let resp = self
            .call("pdd_source_open", json!({ "cookie": cookie }))
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_open 失败: {}", err));
        }
        Ok(resp)
    }

    /// 拼多多窗口导航到指定 URL。
    pub async fn pdd_source_navigate(&self, url: &str) -> Result<Value> {
        let resp = self
            .call("pdd_source_navigate", json!({ "url": url }))
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_navigate 失败: {}", err));
        }
        Ok(resp)
    }

    /// 强制整页重载：Electron 侧为省一次冷启动会跳过「当前 URL 已等于目标」的导航，
    /// 这会让 Rust 侧 `ensure_entry_page` 里「强制重新导航」退化成空操作（页面始终
    /// 停在未水合完成的空壳 /search 上）。仅在确实需要刷新文档时调用。
    pub async fn pdd_source_navigate_force(&self, url: &str) -> Result<Value> {
        let resp = self
            .call("pdd_source_navigate", json!({ "url": url, "force": true }))
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_navigate 失败: {}", err));
        }
        Ok(resp)
    }

    /// 拼多多窗口执行 JS（返回原始执行结果）。
    pub async fn pdd_source_evaluate(&self, script: &str) -> Result<Value> {
        let resp = self
            .call("pdd_source_evaluate", json!({ "script": script }))
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_evaluate 失败: {}", err));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// 抽取拼多多详情页数据（Electron 端已 JSON.stringify 包装，规避 structured clone 限制）。
    pub async fn pdd_source_extract_detail(&self) -> Result<Value> {
        let resp = self.call("pdd_source_extract_detail", Value::Null).await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_extract_detail 失败: {}", err));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// 拼多多「以图搜款」：Electron 主进程下载 `imageUrl` → 注入页面 → 模拟 file input 上传。
    ///
    /// 返回 `{ ok, reason?, size? }`。失败通过 `reason` 说明原因，不抛错吞栈顶。
    ///
    /// 超时须大于处理器最大运行时：探针要等 SPA 水合（`ENTRY_WAIT` 12s）+ 最多 3 轮
    /// 「点击 → 等弹层 → 补点」（约 10s/轮）+ 注入后观察 2s，最坏约 45s。
    /// 沿用 `maozi_login` 的教训：RPC 超时必须大于处理器耗时，否则 Rust 侧提前返回
    /// 超时错误 → 调用方把整个货源窗口判死，本轮采集直接中断。
    pub async fn pdd_source_image_search(&self, image_url: &str) -> Result<Value> {
        let resp = self
            .call_with_timeout(
                "pdd_source_image_search",
                json!({ "imageUrl": image_url }),
                90,
            )
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_image_search 失败: {}", err));
        }
        Ok(resp)
    }

    /// 读取拼多多窗口当前登录态（只读页面，成本极低）。
    ///
    /// 返回 `pdd_check_login.js` 的对象：`{ loggedIn, guest, hasLoginLink, loginHref, ... }`。
    /// 拼多多走 Cookie 鉴权（与 1688 同源），开窗时已把 `source_pdd_cookie` 注入 session，
    /// 本函数只做只读判定：已登录直接放行，未登录由调用方提示去配置 cookie。
    pub async fn pdd_check_login(&self) -> Result<Value> {
        let resp = self
            .pdd_source_evaluate(crate::pdd_source_collector::PDD_CHECK_LOGIN_JS)
            .await?;
        Ok(resp)
    }

    /// 关闭拼多多货源窗口。
    pub async fn pdd_source_close(&self) -> Result<Value> {
        let resp = self.call("pdd_source_close", Value::Null).await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_close 失败: {}", err));
        }
        Ok(resp)
    }

    /// 本轮采集结束后把拼多多窗口复位到空闲占位页（本地 `data:` 页，零业务请求）。
    /// 由 `search_and_extract_gated` 的 trait 出口调用，覆盖主流程全部返回路径；
    /// 复位失败由调用方降级为告警，不改变本轮采集结果。
    ///
    /// 用 5s 短超时而非默认 30s：复位只是本地页导航，且该调用位于
    /// `tokio::join!` 的拼多多分支内，若卡住会拖住 join 记账。超时分支仅清理
    /// pending 并返回 Err，不会 kill 子进程；复位失败等于回到「停在详情页」的
    /// 原有状态，下一 SKU 的 `ensure_entry_page` 仍会正常导航，属于可接受的降级。
    pub async fn pdd_source_reset(&self) -> Result<Value> {
        let resp = self
            .call_with_timeout("pdd_source_reset", Value::Null, 5)
            .await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("pdd_source_reset 失败: {}", err));
        }
        Ok(resp)
    }

    /// 关闭 1688 货源窗口。
    pub async fn source_close(&self) -> Result<Value> {
        let resp = self.call("source_close", Value::Null).await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("source_close 失败: {}", err));
        }
        Ok(resp)
    }

    /// 抽取 1688 详情页数据（Electron 端已做 JSON.stringify 包装，避免 structured clone 限制）。
    pub async fn source_extract_detail(&self) -> Result<Value> {
        let resp = self.call("source_extract_detail", Value::Null).await?;
        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
            return Err(anyhow!("source_extract_detail 失败: {}", err));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// 关闭 Electron 子进程并清理资源。
    ///
    /// 取 `&self`：同一次 kill 可能被多个持有者并发触发，重复调用安全（第二次已无句柄）。
    pub async fn kill(&self) -> Result<()> {
        // 先尝试优雅关闭
        let _ = self.close_window().await;

        // 置位「主动关闭意图」：随后 stdout reader 看到 EOF 会判 graceful，
        // 而不是无条件 ERROR（O7：42 次窗口重建不再被误报成 RPC 通道关闭）。
        SHUTDOWN_INTENT.store(true, Ordering::SeqCst);

        // 一次性摘走 stdin / child 句柄，之后不再持 io 锁做耗时操作。
        let (stdin, child_opt, pending) = {
            let mut io = self.io.lock().await;
            (io.stdin.take(), io.child.take(), io.pending.clone())
        };

        // 关闭 stdin（触发 Electron 端的 stdin end 事件，自动退出）
        if let Some(stdin) = stdin {
            let mut guard = stdin.lock().await;
            let _ = guard.shutdown().await;
        }

        // 等待并回收子进程；强制终止后也必须 wait，避免僵尸进程。
        if let Some(mut child) = child_opt {
            let pid = child.id().unwrap_or(0);
            let batch_id = ELECTRON_BATCH_COUNTER
                .load(Ordering::SeqCst)
                .saturating_sub(1);
            let pending_left = pending.lock().await.len();
            match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
                Ok(Ok(status)) if status.success() => {
                    log::info!(
                        "event=electron_exit intent=graceful exit_code={} pending={} pid={} batch_id={} 子进程正常退出，退出码: {:?}",
                        status.code().unwrap_or(0), pending_left, pid, batch_id, status.code()
                    );
                }
                Ok(Ok(status)) => {
                    #[cfg(unix)]
                    let signal = status.signal();
                    #[cfg(not(unix))]
                    let signal: Option<i32> = None;
                    let exit_code = status.code().unwrap_or(-1);
                    let line = format!(
                        "event=electron_exit intent=unexpected exit_code={} pending={} pid={} batch_id={} 子进程异常退出，退出码: {:?}, 信号: {:?}",
                        exit_code, pending_left, pid, batch_id, status.code(), signal
                    );
                    // 仅 intent=unexpected && exit_code!=0 落 ERROR（O7 / §4.5 G6）。
                    if exit_code != 0 {
                        log::error!("{}", line);
                    } else {
                        log::warn!("{}", line);
                    }
                }
                Ok(Err(e)) => {
                    log::warn!("[Electron] 等待子进程退出失败: {}", e);
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                }
                Err(_) => {
                    log::warn!("[Electron] 子进程退出超时（5s），强制终止");
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                }
            }
        }

        Ok(())
    }

    /// 关闭 Electron 子进程（等价 `kill`）。
    pub async fn close(&self) -> Result<()> {
        self.kill().await
    }
}

impl Drop for ElectronDriver {
    fn drop(&mut self) {
        // 确保子进程被清理。Drop 不能 await，用 try_lock 非阻塞取 io：
        // 若正被 kill 占用或已被 rebind 搬空，拿不到句柄也无需再处理。
        if let Ok(mut io) = self.io.try_lock() {
            if let Some(mut child) = io.child.take() {
                let _ = child.start_kill();
                log::warn!("[Electron] ElectronDriver 被 drop，已强制终止子进程");
            }
        }
    }
}

#[cfg(test)]
mod tests_electron_driver;
