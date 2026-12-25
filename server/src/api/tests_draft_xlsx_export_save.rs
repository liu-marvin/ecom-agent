//! `handlers.rs` 中草稿 xlsx 导出「下载目录落盘副本」相关 helper 的单测。
//!
//! 覆盖：毫秒文件名不重复、percent 编码/解码往返、下载目录解析与降级链、
//! 首选目录不可写时降级并回传实际写入目录、写盘失败不影响导出响应、
//! Content-Disposition 的 filename 与 X-Exported-File 完全一致。
use super::*;
use std::ffi::OsStr;

const XLSX_CONTENT_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
// 毫秒级：Content-Disposition filename / X-Exported-File / 实际落盘文件三者共用
// 同一个名字（主理人裁决：已统一，勿再拆开）
const EXPORT_FILENAME: &str = "drafts_export_20261112_001530_123.xlsx";
const CD_HEADER: &str = "attachment; filename=\"drafts_export_20261112_001530_123.xlsx\"";

// ---------------- 文件名生成 ----------------

#[test]
fn draft_xlsx_export_save_filename_is_ascii_and_deterministic() {
    let f = draft_xlsx_save_filename("20261112_001530_123");
    assert_eq!(f, EXPORT_FILENAME);
    assert!(
        f.is_ascii(),
        "文件名必须是纯 ASCII，才能直接放进 HeaderValue"
    );
    assert!(f.ends_with(".xlsx"));
    // 纯函数：同一 stamp 必须得到同一文件名
    assert_eq!(f, draft_xlsx_save_filename("20261112_001530_123"));
    assert_ne!(
        draft_xlsx_save_filename("20261112_001530_123"),
        draft_xlsx_save_filename("20261112_001530_124")
    );
}

#[test]
fn draft_xlsx_export_save_filename_never_repeats_within_a_second() {
    // 同一秒内 1000 个毫秒值 → 1000 个互不相同的文件名
    let mut seen = std::collections::HashSet::new();
    for ms in 0..1000u32 {
        let stamp = format!("20261112_001530_{:03}", ms);
        let name = draft_xlsx_save_filename(&stamp);
        assert!(
            seen.insert(name.clone()),
            "毫秒 {} 生成了重复文件名 {}",
            ms,
            name
        );
    }
    assert_eq!(seen.len(), 1000);
}

#[test]
fn draft_xlsx_export_save_stamp_has_3_digit_millis() {
    let a = chrono::Local::now();
    let b = a + chrono::Duration::milliseconds(1);
    let stamp_a = draft_xlsx_save_stamp(a);
    let stamp_b = draft_xlsx_save_stamp(b);

    // `YYYYmmdd_HHMMSS_mmm` 恒为 19 个 ASCII 字符：数字或下划线
    assert_eq!(stamp_a.len(), 19);
    assert_eq!(stamp_b.len(), 19);
    assert!(stamp_a.bytes().all(|b| b.is_ascii_digit() || b == b'_'));
    assert_ne!(stamp_a, stamp_b, "相隔 1ms 的时间戳不能相同");
    assert_ne!(
        draft_xlsx_save_filename(&stamp_a),
        draft_xlsx_save_filename(&stamp_b),
        "相隔 1ms 的两次点击不能生成同名文件"
    );
}

// ---------------- percent 编码 / 解码 ----------------

#[test]
fn draft_xlsx_export_percent_encode_rules() {
    // RFC3986 unreserved 原样保留
    assert_eq!(percent_encode_bytes(b"AZaz09-_.~"), "AZaz09-_.~");
    // 非 ASCII / 非 URL 安全字节逐字节 %XX 大写编码
    assert_eq!(percent_encode_bytes(b" "), "%20");
    assert_eq!(percent_encode_bytes(b"%"), "%25");
    assert_eq!(percent_encode_bytes(b"/"), "%2F");
    assert_eq!(percent_encode_bytes(&[0xE5, 0xBC, 0xA0]), "%E5%BC%A0");
    assert_eq!(percent_encode_bytes(&[0x00, 0xFF]), "%00%FF");

    const ALLOWED: &[u8] = b"-_.~%";
    let encoded = percent_encode_bytes("/Users/张三/Downloads".as_bytes());
    assert!(encoded.is_ascii());
    assert!(encoded
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || ALLOWED.contains(&b)));
    assert!(!encoded.contains('张'), "中文不得出现在 header value 里");
    assert_eq!(encoded, "%2FUsers%2F%E5%BC%A0%E4%B8%89%2FDownloads");
}

#[test]
fn draft_xlsx_export_percent_encode_decode_roundtrip() {
    let cases = [
        "/Users/marvin/Downloads",
        "/Users/张三/下载/Downloads",
        "/Users/a b&c=1%(x)/Downloads",
        "/Users/marvin/Library/Application Support/AI选品工具/exports",
        "C:\\Users\\李四\\Downloads",
        "",
    ];
    for raw in cases {
        let encoded = percent_encode_bytes(raw.as_bytes());
        assert!(encoded.is_ascii(), "编码结果必须纯 ASCII: {}", encoded);
        let decoded = percent_decode_bytes(&encoded).expect("合法 %XX 序列应可解码");
        assert_eq!(decoded, raw.as_bytes());
        assert_eq!(String::from_utf8(decoded).unwrap(), raw);
    }
    // 任意字节（含非法 UTF-8）也应无损往返
    let raw_bytes: Vec<u8> = (0u8..=255u8).collect();
    let encoded = percent_encode_bytes(&raw_bytes);
    assert_eq!(percent_decode_bytes(&encoded), Some(raw_bytes));
}

#[test]
fn draft_xlsx_export_percent_decode_rejects_invalid_escapes() {
    assert!(percent_decode_bytes("%").is_none());
    assert!(percent_decode_bytes("%E").is_none());
    assert!(percent_decode_bytes("%ZZ").is_none());
    assert_eq!(percent_decode_bytes("%2F"), Some(vec![b'/']));
    assert_eq!(percent_decode_bytes("%2f"), Some(vec![b'/']));
}

#[test]
fn draft_xlsx_export_percent_encode_path_handles_non_ascii_dir() {
    let dir = draft_xlsx_downloads_dir(Some(OsStr::new("/Users/张三"))).unwrap();
    let encoded = percent_encode_path(&dir);
    assert!(encoded.is_ascii());
    let decoded = percent_decode_bytes(&encoded).unwrap();
    assert_eq!(String::from_utf8(decoded).unwrap(), "/Users/张三/Downloads");
}

// ---------------- 下载目录解析与降级链 ----------------

#[test]
fn draft_xlsx_export_downloads_dir_resolution() {
    assert_eq!(
        draft_xlsx_downloads_dir(Some(OsStr::new("/Users/marvin"))),
        Some(std::path::PathBuf::from("/Users/marvin/Downloads"))
    );
    assert_eq!(
        draft_xlsx_downloads_dir(Some(OsStr::new("/Users/张三"))),
        Some(std::path::PathBuf::from("/Users/张三/Downloads"))
    );
    assert_eq!(
        draft_xlsx_downloads_dir(Some(OsStr::new("relative/home"))),
        Some(std::path::PathBuf::from("relative/home/Downloads"))
    );
    // HOME 不可用 / 为空 → 首选目录 None（但候选链仍会追加 temp_dir 兜底）
    assert_eq!(draft_xlsx_downloads_dir(None), None);
    assert_eq!(draft_xlsx_downloads_dir(Some(OsStr::new(""))), None);
}

#[test]
fn draft_xlsx_export_candidate_dirs_priority() {
    let temp = std::path::Path::new("/tmp");
    let dirs = draft_xlsx_candidate_dirs(Some(OsStr::new("/Users/marvin")), temp);
    assert_eq!(dirs.len(), 3, "必须有「首选 + 备用 + temp 兜底」三个候选");
    assert_eq!(dirs[0], std::path::PathBuf::from("/Users/marvin/Downloads"));
    if cfg!(target_os = "macos") {
        assert_eq!(
            dirs[1],
            std::path::PathBuf::from(
                "/Users/marvin/Library/Application Support/AI选品工具/exports"
            )
        );
    } else {
        assert_eq!(
            dirs[1],
            std::path::PathBuf::from("/Users/marvin/.ai-product-tool/exports")
        );
    }
    assert_eq!(dirs[2], temp.join("ai-product-tool-exports"));
    // 备用目录含中文/空格，编码后仍必须是纯 ASCII 且可还原
    assert!(percent_encode_path(&dirs[1]).is_ascii());
    assert_eq!(
        String::from_utf8(percent_decode_bytes(&percent_encode_path(&dirs[1])).unwrap()).unwrap(),
        dirs[1].to_string_lossy()
    );
}

#[test]
fn draft_xlsx_export_candidate_dirs_still_has_fallback_without_home() {
    let temp = std::path::Path::new("/tmp");
    for home in [None, Some(OsStr::new(""))] {
        let dirs = draft_xlsx_candidate_dirs(home, temp);
        assert_eq!(
            dirs.len(),
            1,
            "HOME 不可用时仍必须保留 temp_dir 兜底，不能静默丢弃"
        );
        assert_eq!(dirs[0], temp.join("ai-product-tool-exports"));
    }
}

#[test]
fn draft_xlsx_export_dir_reported_to_frontend_is_absolute() {
    let abs = std::path::PathBuf::from("/Users/张三/Downloads");
    assert_eq!(draft_xlsx_absolute_dir(abs.clone()), abs);
    assert!(draft_xlsx_absolute_dir(abs).is_absolute());

    let cwd = std::env::current_dir().expect("应能取到当前工作目录");
    let made_abs = draft_xlsx_absolute_dir(std::path::PathBuf::from("relative/home/Downloads"));
    assert!(made_abs.is_absolute());
    assert_eq!(made_abs, cwd.join("relative/home/Downloads"));

    // 绝对路径经编码后仍是纯 ASCII（前端 decodeURIComponent 可还原）
    let encoded = percent_encode_path(&made_abs);
    assert!(encoded.is_ascii());
}

// ---------------- 写盘降级 / 失败都不影响导出 ----------------

#[test]
fn draft_xlsx_export_write_copy_creates_dir_and_writes_bytes() {
    let mut dir = std::env::temp_dir();
    dir.push(format!(
        "ai_tool_core_draft_xlsx_test_{}_{}",
        std::process::id(),
        chrono::Local::now().format("%H%M%S%3f")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let bytes = b"PK\x03\x04test".to_vec();

    let path = write_draft_xlsx_copy(&dir, "drafts_export_test.xlsx", &bytes)
        .expect("create_dir_all + write 应成功");
    assert_eq!(path, dir.join("drafts_export_test.xlsx"));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn draft_xlsx_export_unwritable_dir_returns_err() {
    // current_exe() 是一个普通文件，把它当父目录时 create_dir_all 必然失败。
    // 这里不设置/修改任何环境变量，避免并行单测互相干扰。
    let exe = std::env::current_exe().expect("应能取到测试二进制路径");
    let impossible_dir = exe.join("Downloads");
    let result = write_draft_xlsx_copy(&impossible_dir, "drafts_export_test.xlsx", b"x");
    assert!(
        result.is_err(),
        "目录不可创建时应返回 Err，由调用方降级处理"
    );
}

#[test]
fn draft_xlsx_export_first_writable_dir_falls_back() {
    let dirs = vec![
        std::path::PathBuf::from("/Users/marvin/Downloads"),
        std::path::PathBuf::from("/Users/marvin/Application Support/exports"),
        std::path::PathBuf::from("/tmp/ai-product-tool-exports"),
    ];
    // 模拟 macOS TCC 拒绝 Downloads + 备用目录，只有 temp_dir 兜底成功
    let fake = |dir: &std::path::Path,
                _name: &str,
                _bytes: &[u8]|
     -> std::io::Result<std::path::PathBuf> {
        if dir == dirs[0].as_path() || dir == dirs[1].as_path() {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "TCC denied",
            ))
        } else {
            Ok(dir.join("x.xlsx"))
        }
    };
    let got = first_writable_dir(&dirs, "x.xlsx", b"x", fake);
    assert_eq!(got, Some(dirs[2].clone()), "必须回传实际写成功的目录");
}

#[test]
fn draft_xlsx_export_first_writable_dir_all_fail_returns_none() {
    let dirs = vec![
        std::path::PathBuf::from("/tmp/a"),
        std::path::PathBuf::from("/tmp/b"),
    ];
    let always_fail = |_dir: &std::path::Path,
                       _name: &str,
                       _bytes: &[u8]|
     -> std::io::Result<std::path::PathBuf> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Other,
            "read-only fs",
        ))
    };
    assert_eq!(first_writable_dir(&dirs, "x.xlsx", b"x", always_fail), None);
}

#[test]
fn draft_xlsx_export_fallback_writes_real_file_in_reported_dir() {
    // 首选候选的父节点是普通文件（必然失败），第二个是真实临时目录（必然成功）；
    // 验证「返回的目录」就是文件真正落地的目录。
    let exe = std::env::current_exe().expect("应能取到测试二进制路径");
    let bad = exe.join("Downloads");
    let mut good = std::env::temp_dir();
    good.push(format!(
        "ai_tool_core_fallback_{}_{}",
        std::process::id(),
        chrono::Local::now().format("%H%M%S%3f")
    ));
    let _ = std::fs::remove_dir_all(&good);

    let dirs = vec![bad.clone(), good.clone()];
    let bytes = b"PK\x03\x04fallback".to_vec();
    let got = first_writable_dir(
        &dirs,
        "drafts_export_fallback.xlsx",
        &bytes,
        write_draft_xlsx_copy,
    );
    assert_eq!(got, Some(good.clone()));
    assert_eq!(
        std::fs::read(good.join("drafts_export_fallback.xlsx")).unwrap(),
        bytes
    );

    let _ = std::fs::remove_dir_all(&good);
}

#[tokio::test]
async fn draft_xlsx_export_save_failure_keeps_success_response() {
    // 所有候选目录都不可写 → save = None
    let bytes = b"PK\x03\x04fake-xlsx".to_vec();
    let res = draft_xlsx_success_response(bytes.clone(), EXPORT_FILENAME, None);

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get("Content-Type").unwrap().to_str().unwrap(),
        XLSX_CONTENT_TYPE
    );
    assert_eq!(
        res.headers()
            .get("Content-Disposition")
            .unwrap()
            .to_str()
            .unwrap(),
        CD_HEADER
    );
    // 关键：落盘失败时绝不附加 X-Exported-* 头
    assert!(res.headers().get("X-Exported-File").is_none());
    assert!(res.headers().get("X-Exported-Dir").is_none());
    // body 仍必须是原始 xlsx 字节（导出本身不受影响）
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("响应体应可读");
    assert_eq!(body.as_ref(), bytes.as_slice());
}

#[tokio::test]
async fn draft_xlsx_export_save_success_adds_ascii_headers() {
    let bytes = b"PK\x03\x04fake-xlsx".to_vec();
    let save = DraftXlsxSaveInfo {
        // 模拟降级到「App Support」备用目录：含空格 + 中文
        dir_encoded: percent_encode_path(std::path::Path::new(
            "/Users/张三/Library/Application Support/AI选品工具/exports",
        )),
    };
    let res = draft_xlsx_success_response(bytes.clone(), EXPORT_FILENAME, Some(save));

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get("Content-Type").unwrap().to_str().unwrap(),
        XLSX_CONTENT_TYPE
    );
    assert_eq!(
        res.headers()
            .get("Content-Disposition")
            .unwrap()
            .to_str()
            .unwrap(),
        CD_HEADER
    );

    let file = res
        .headers()
        .get("X-Exported-File")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(file, EXPORT_FILENAME);
    assert!(file.is_ascii());

    let dir = res
        .headers()
        .get("X-Exported-Dir")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(dir.is_ascii(), "中文/空格目录不能直接塞进 HTTP header");
    assert_eq!(
        String::from_utf8(percent_decode_bytes(dir).unwrap()).unwrap(),
        "/Users/张三/Library/Application Support/AI选品工具/exports"
    );

    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("响应体应可读");
    assert_eq!(body.as_ref(), bytes.as_slice());
}

#[test]
fn draft_xlsx_export_three_names_are_one() {
    // 主理人裁决：浏览器下载名 = 前端 toast 提示名 = 实际落盘名，三者逐字相同。
    // 用同一个文件名生成器拿名字（与 handler 里 `let filename = ...` 完全同构）。
    let filename = draft_xlsx_save_filename("20261112_001530_123");
    assert_eq!(filename, EXPORT_FILENAME);

    // ① 浏览器下载名：解析 Content-Disposition
    let save = DraftXlsxSaveInfo {
        dir_encoded: percent_encode_path(std::path::Path::new("/tmp/ai-product-tool-exports")),
    };
    let res = draft_xlsx_success_response(b"PK".to_vec(), &filename, Some(save));
    let cd = res
        .headers()
        .get("Content-Disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(
        cd, CD_HEADER,
        "CD 附件名必须是毫秒级名字，不得回退成秒级格式"
    );
    let cd_name = cd
        .strip_prefix("attachment; filename=\"")
        .and_then(|s| s.strip_suffix('"'))
        .expect("CD 应为 attachment; filename=\"...\" 形态")
        .to_string();

    // ② 前端 toast 名：X-Exported-File
    let header_name = res
        .headers()
        .get("X-Exported-File")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(
        header_name, cd_name,
        "X-Exported-File 必须与 CD filename 逐字相同"
    );
    assert_eq!(header_name, filename);

    // ③ 实际落盘名：把同一个 filename 传给写盘函数，检查落地的文件名
    let mut dir = std::env::temp_dir();
    dir.push(format!(
        "ai_tool_core_three_names_{}_{}",
        std::process::id(),
        chrono::Local::now().format("%H%M%S%3f")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let path = write_draft_xlsx_copy(&dir, &filename, b"PK\x03\x04").expect("临时目录应可写");
    assert_eq!(path.file_name().unwrap().to_string_lossy(), filename);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"PK\x03\x04".to_vec(),
        "落盘字节必须与响应 body 一致"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
