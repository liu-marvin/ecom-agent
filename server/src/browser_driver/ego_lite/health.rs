//! EgoLite (`ego-browser`) CLI 健康检查与 Profile 列表解析。

use serde::{Deserialize, Serialize};
use std::process::Command;

#[cfg(test)]
#[path = "tests_ego_lite_health.rs"]
mod tests_ego_lite_health;

/// 最低支持的 ego-browser 主版本号。
/// 当前 ego lite CLI 为 0.6.x（`--session` 已可用），故接受 0.x；设为 0 表示只要求能解析出版本号。
const MIN_MAJOR_VERSION: u64 = 0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EgoLiteProfile {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EgoLiteHealth {
    pub available: bool,
    pub version: Option<String>,
    pub profiles: Vec<EgoLiteProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 检查本机 `ego-browser` CLI 可用性、版本与 Profile 列表
pub async fn check_egolite_health() -> EgoLiteHealth {
    tokio::task::spawn_blocking(|| check_egolite_health_with_bin("ego-browser"))
        .await
        .unwrap_or_else(|e| EgoLiteHealth {
            available: false,
            version: None,
            profiles: Vec::new(),
            error: Some(format!("健康检查任务异常: {e}")),
        })
}

pub fn check_egolite_health_with_bin(bin: &str) -> EgoLiteHealth {
    let ver_out = match Command::new(bin).arg("--version").output() {
        Ok(out) => out,
        Err(e) => {
            return EgoLiteHealth {
                available: false,
                version: None,
                profiles: Vec::new(),
                error: Some(format!("未找到 {bin} CLI: {e}")),
            };
        }
    };

    if !ver_out.status.success() {
        let stderr = String::from_utf8_lossy(&ver_out.stderr).trim().to_string();
        return EgoLiteHealth {
            available: false,
            version: None,
            profiles: Vec::new(),
            error: Some(format!("{bin} --version 执行失败: {stderr}")),
        };
    }

    // ego-browser 把版本信息写到 stderr（stdout 为空），必须合并两路输出再解析。
    let raw_ver = {
        let mut s = String::from_utf8_lossy(&ver_out.stdout).into_owned();
        s.push_str(&String::from_utf8_lossy(&ver_out.stderr));
        s.trim().to_string()
    };
    let version = match parse_and_validate_version(&raw_ver) {
        Ok(v) => v,
        Err(err) => {
            return EgoLiteHealth {
                available: false,
                version: if raw_ver.is_empty() {
                    None
                } else {
                    Some(raw_ver)
                },
                profiles: Vec::new(),
                error: Some(err),
            };
        }
    };

    let profiles = match Command::new(bin).args(["import", "list"]).output() {
        Ok(out) if out.status.success() => {
            // 同样合并 stderr：`import list` 的 Profile 表也可能走 stderr。
            let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&out.stderr));
            parse_profiles_output(&s)
        }
        _ => Vec::new(),
    };

    EgoLiteHealth {
        available: true,
        version: Some(version),
        profiles,
        error: None,
    }
}

/// 从 `--version` 的多行输出里提取 ego-browser 自身的版本号。
///
/// 真实输出形如：
/// ```text
/// ego-browser 0.6.4.33
///   chromium 158.0.8127.89
///   node v26.13.0
/// ```
/// 必须取**第一个**「数字.数字」形态的 token（即 ego-browser 版本），
/// 不能取最后一个（那会是 node 版本，导致误判）。
pub(crate) fn parse_and_validate_version(raw: &str) -> std::result::Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("ego-browser --version 返回为空".to_string());
    }

    let token = trimmed
        .split_whitespace()
        .map(|t| t.trim_start_matches('v'))
        .find(|t| {
            let first = t.split('.').next().unwrap_or("");
            !first.is_empty() && first.chars().all(|c| c.is_ascii_digit()) && t.contains('.')
        })
        .ok_or_else(|| format!("无法解析 ego-browser 版本号: {trimmed}"))?;

    let major_str = token.split('.').next().unwrap_or("");
    let major: u64 = major_str
        .parse()
        .map_err(|_| format!("无法解析 ego-browser 版本号: {trimmed}"))?;

    if major < MIN_MAJOR_VERSION {
        return Err(format!(
            "ego-browser 版本过低 ({token})，最低要求 {MIN_MAJOR_VERSION}.0.0"
        ));
    }

    Ok(token.to_string())
}

/// 解析 `ego-browser import list` 输出（支持 JSON 数组或制表符/空格分隔文本）
pub(crate) fn parse_profiles_output(stdout: &str) -> Vec<EgoLiteProfile> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if let Ok(items) = serde_json::from_str::<Vec<EgoLiteProfile>>(trimmed) {
        return items;
    }

    let mut profiles = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("ID") {
            continue;
        }
        let mut parts = line.splitn(2, |c: char| c == '\t' || c == ' ');
        if let Some(id) = parts.next().map(str::trim).filter(|s| !s.is_empty()) {
            let name = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            profiles.push(EgoLiteProfile {
                id: id.to_string(),
                name: name.to_string(),
            });
        }
    }
    profiles
}
