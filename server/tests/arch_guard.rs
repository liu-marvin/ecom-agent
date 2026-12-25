//! 仓库架构与跨智能体防漂移守护测试（G5 机械门禁）。
//!
//! 随 `cargo test --workspace` 自动执行，禁止核心域渗入基础设施或平台硬编码、
//! 禁止持久层回归 SQLite 方言与全局单例、禁止前端新目录出现非 TS 文件及业务公式。

use std::fs;
use std::path::{Path, PathBuf};

fn server_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    server_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(server_dir)
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("无法读取架构检查目标文件 {}: {e}", path.display()))
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.exists() {
        return;
    }
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("无法遍历目录 {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("读取目录项失败: {e}"));
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// 仅截取 `#[cfg(test)]` 之前的生产代码文本，避免测试夹具触发误报。
fn prod_rust_source(path: &Path) -> String {
    let raw = read_text(path);
    let mut lines = Vec::new();
    for line in raw.lines() {
        if line.trim() == "#[cfg(test)]" {
            break;
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// 去掉 Rust / TOML / SQL 单行注释后再检查关键词，避免注释说明引起误报。
fn strip_line_comments(content: &str, prefix: &str) -> String {
    content
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with(prefix) {
                ""
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn contains_word_ci(haystack: &str, word: &str) -> bool {
    let lower = haystack.to_ascii_lowercase();
    let target = word.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(pos) = lower[start..].find(&target) {
        let abs = start + pos;
        let end = abs + target.len();
        let left_ok =
            abs == 0 || !(bytes[abs - 1].is_ascii_alphanumeric() || bytes[abs - 1] == b'_');
        let right_ok =
            end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if left_ok && right_ok {
            return true;
        }
        start = abs + target.len();
    }
    false
}

#[test]
fn test_governance_files_present_and_linked() {
    let root = repo_root();
    let required = [
        "AGENTS.md",
        "CLAUDE.md",
        "GEMINI.md",
        ".cursor/rules/00-architecture.mdc",
        "docs/系统演进架构蓝图-DDD与平台化演进指南.md",
        "docs/选品系统去幻觉与系统化优化技术方案.md",
        "docs/adr/ADR-0001-cargo-workspace-ddd-isolation.md",
        "docs/adr/ADR-0002-incremental-typescript-and-biome.md",
        "docs/adr/ADR-0003-database-port-isolation-before-sqlx.md",
        "docs/adr/ADR-0004-declarative-selection-policy.md",
        "docs/adr/ADR-0005-multi-agent-governance-guardrails.md",
        "docs/adr/ADR-0006-thin-frontend-and-erp-context-expansion.md",
        "server/rustfmt.toml",
        "server/clippy.toml",
        "server/deny.toml",
    ];
    for rel in required {
        let full = root.join(rel);
        assert!(full.exists(), "缺少治理关键文件：{}", full.display());
    }
    for pointer in [
        "CLAUDE.md",
        "GEMINI.md",
        ".cursor/rules/00-architecture.mdc",
    ] {
        let text = read_text(&root.join(pointer));
        assert!(
            text.contains("AGENTS.md"),
            "{pointer} 必须显式指向 AGENTS.md"
        );
        assert!(
            text.contains("系统演进架构蓝图"),
            "{pointer} 必须显式指向架构演进蓝图"
        );
    }
}

#[test]
fn test_pure_crates_ban_infra_dependencies() {
    let banned = [
        "rusqlite", "sqlx", "sea-orm", "axum", "reqwest", "tokio", "scraper",
    ];
    for crate_name in ["platform-spi", "selection-core"] {
        let cargo_toml = server_dir()
            .join("crates")
            .join(crate_name)
            .join("Cargo.toml");
        let text = strip_line_comments(&read_text(&cargo_toml), "#");
        for dep in banned {
            assert!(
                !contains_word_ci(&text, dep),
                "纯领域 Crate {crate_name} 严禁引入基础设施依赖 {dep}"
            );
        }
    }
}

#[test]
fn test_selection_core_is_platform_agnostic_and_stateless() {
    let mut files = Vec::new();
    collect_files(&server_dir().join("crates/selection-core/src"), &mut files);
    let banned_platforms = ["ozon", "maozi", "wildberries", "tiktok", "noon", "yandex"];
    let banned_patterns = ["serde_json::Value", "OnceLock", "LazyLock", "lazy_static"];

    for file in files {
        if file.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        if file
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with("tests_"))
        {
            continue;
        }
        let code = strip_line_comments(&prod_rust_source(&file), "//");
        for plat in banned_platforms {
            assert!(
                !contains_word_ci(&code, plat),
                "{} 不得出现具体平台硬编码：{plat}",
                file.display()
            );
        }
        for pat in banned_patterns {
            assert!(
                !code.contains(pat),
                "{} 不得使用动态字典或全局单例：{pat}",
                file.display()
            );
        }
    }
}

#[test]
fn test_selection_store_ansi_sql_and_no_singleton() {
    let mut rs_files = Vec::new();
    collect_files(
        &server_dir().join("crates/selection-store/src"),
        &mut rs_files,
    );
    let banned_rs = [
        "INSERT OR REPLACE",
        "INSERT OR IGNORE",
        "localtime",
        "where_sql",
        "OnceLock",
        "LazyLock",
        "db::db()",
        "serde_json::Value",
    ];
    for file in rs_files {
        if file.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let code = strip_line_comments(&prod_rust_source(&file), "//");
        for pat in banned_rs {
            assert!(
                !code.contains(pat),
                "selection-store 文件 {} 违反持久化红线：包含 {pat}",
                file.display()
            );
        }
    }

    let mut sql_files = Vec::new();
    collect_files(&server_dir().join("migrations"), &mut sql_files);
    let banned_sql = ["INSERT OR REPLACE", "INSERT OR IGNORE", "localtime"];
    for file in sql_files {
        if file.extension().and_then(|s| s.to_str()) != Some("sql") {
            continue;
        }
        let sql = strip_line_comments(&read_text(&file), "--");
        for pat in banned_sql {
            assert!(
                !sql.to_ascii_uppercase().contains(&pat.to_ascii_uppercase()),
                "迁移脚本 {} 不得使用非 ANSI 方言：{pat}",
                file.display()
            );
        }
    }
}

fn contains_assignment(text: &str, ident: &str) -> bool {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(pos) = text[start..].find(ident) {
        let abs = start + pos;
        let left_ok =
            abs == 0 || !(bytes[abs - 1].is_ascii_alphanumeric() || bytes[abs - 1] == b'_');
        let mut idx = abs + ident.len();
        if left_ok {
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < bytes.len()
                && bytes[idx] == b'='
                && (idx + 1 >= bytes.len() || bytes[idx + 1] != b'=')
            {
                return true;
            }
        }
        start = abs + ident.len();
    }
    false
}

#[test]
fn test_frontend_new_dirs_typescript_and_thin_client() {
    let root = repo_root();
    let guarded_dirs = [
        "frontend/src/contracts",
        "frontend/src/clients",
        "frontend/src/components/selection",
    ];
    let banned_biz_formulas = [
        "0.1803",
        "0.1667",
        "variable_rate",
        "fixed_cost",
        "actual_margin_at",
    ];
    let banned_assign_idents = ["breakeven_price", "breakevenPrice"];
    for rel_dir in guarded_dirs {
        let mut files = Vec::new();
        collect_files(&root.join(rel_dir), &mut files);
        for file in files {
            let ext = file.extension().and_then(|s| s.to_str()).unwrap_or("");
            assert!(
                ext == "ts" || ext == "tsx",
                "前端新目录 {} 强制 TypeScript，禁止文件：{}",
                rel_dir,
                file.display()
            );
            let text = read_text(&file);
            for kw in banned_biz_formulas {
                assert!(
                    !text.contains(kw),
                    "违反瘦前端红线（ADR-0006）：{} 不得包含业务公式关键字 {kw}",
                    file.display()
                );
            }
            for ident in banned_assign_idents {
                assert!(
                    !contains_assignment(&text, ident),
                    "违反瘦前端红线（ADR-0006）：{} 不得赋值计算 {ident}",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn test_reqwest_system_proxy_stays_disabled() {
    let cargo_toml = strip_line_comments(&read_text(&server_dir().join("Cargo.toml")), "#");
    let reqwest_line = cargo_toml
        .lines()
        .find(|line| line.trim_start().starts_with("reqwest"))
        .expect("server/Cargo.toml 必须声明 reqwest 依赖");
    assert!(
        reqwest_line.contains("default-features = false"),
        "reqwest 必须保持 default-features = false"
    );
    assert!(
        !reqwest_line.contains("system-proxy")
            && !reqwest_line.contains("macos-system-configuration"),
        "严禁为 reqwest 启用 system-proxy 或 macos-system-configuration"
    );
}
