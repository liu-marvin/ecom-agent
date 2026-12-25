use super::*;

#[test]
fn health_check_reports_error_when_binary_missing() {
    let health = check_egolite_health_with_bin("/nonexistent/ego-browser-cli");
    assert!(!health.available);
    assert!(health.version.is_none());
    assert!(health.profiles.is_empty());
    let err = health.error.expect("should report missing binary error");
    assert!(err.contains("未找到"));
}

#[test]
fn parse_version_accepts_zero_major_and_multiline_output() {
    assert_eq!(parse_and_validate_version("1.4.2").unwrap(), "1.4.2");
    assert_eq!(
        parse_and_validate_version("ego-browser v2.0.1").unwrap(),
        "2.0.1"
    );
    // 真实 CLI 版本为 0.6.x，主版本 0 应被接受。
    assert_eq!(parse_and_validate_version("0.9.5").unwrap(), "0.9.5");

    // 真实 `--version` 多行输出：必须取第一行 ego-browser 版本，不能取 node 版本。
    let multiline = "ego-browser 0.6.4.33\n  chromium 158.0.8127.89\n  node v26.13.0";
    assert_eq!(parse_and_validate_version(multiline).unwrap(), "0.6.4.33");

    let err_empty = parse_and_validate_version("   ").unwrap_err();
    assert!(err_empty.contains("为空"));

    let err_bad = parse_and_validate_version("unknown").unwrap_err();
    assert!(err_bad.contains("无法解析"));
}

#[test]
fn parse_profiles_supports_json_and_text() {
    let json_out = r#"[{"id":"p1","name":"Default"},{"id":"p2","name":"Work"}]"#;
    let parsed_json = parse_profiles_output(json_out);
    assert_eq!(parsed_json.len(), 2);
    assert_eq!(parsed_json[0].id, "p1");
    assert_eq!(parsed_json[1].name, "Work");

    let text_out = "ID\tNAME\np1\tDefault Profile\np2\tOzon Shop\n";
    let parsed_text = parse_profiles_output(text_out);
    assert_eq!(parsed_text.len(), 2);
    assert_eq!(parsed_text[0].id, "p1");
    assert_eq!(parsed_text[0].name, "Default Profile");
    assert_eq!(parsed_text[1].id, "p2");
}
