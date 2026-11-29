use super::*;

#[test]
fn test_python_build_entry_builder() {
    let e = PythonBuildEntry::builder()
        .key("k".to_string())
        .url("u".to_string())
        .filename("f".to_string())
        .sha256(Some("s".to_string()))
        .raw(serde_json::json!({"url":"u","sha256":"s"}))
        .build();
    assert_eq!(e.key, "k");
    assert_eq!(e.sha256, Some("s".to_string()));

    let url = "https://e/p%2B3.tar.gz";
    let p = PythonBuildEntry::builder()
        .key("e".to_string())
        .url(url.to_string())
        .filename(
            url.rfind('/')
                .map(|p| url[p + 1..].replace("%2B", "+").to_string())
                .unwrap_or_default(),
        )
        .raw(serde_json::json!({"url":url}))
        .build();
    assert_eq!(p.filename, "p+3.tar.gz");

    let x = PythonBuildEntry::builder()
        .key("x".to_string())
        .url("".to_string())
        .filename("".to_string())
        .raw(serde_json::json!({}))
        .build();
    assert_eq!(x.url, "");
    assert_eq!(x.sha256, None);
}

fn build_entry_json(
    os: &str,
    family: &str,
    variant: &str,
    libc: &str,
) -> serde_json::Value {
    serde_json::json!({
        "major": 3,
        "minor": 12,
        "os": os,
        "libc": libc,
        "arch": { "family": family, "variant": variant },
        "url": "https://example.com/cpython-3.12-install_only_stripped.tar.gz",
    })
}

#[test]
fn test_platform_match_accepts_linux_aarch64() {
    let entry = build_entry_json("linux", "aarch64", "", "gnu");
    assert!(platform_match(&entry));
    assert!(is_target_entry("cpython-3.12-linux-aarch64-gnu", &entry));
}

#[test]
fn test_platform_match_accepts_existing_targets() {
    assert!(platform_match(&build_entry_json(
        "linux", "x86_64", "", "gnu"
    )));
    assert!(platform_match(&build_entry_json(
        "windows", "x86_64", "", "none"
    )));
}

#[test]
fn test_platform_match_rejects_out_of_scope_targets() {
    // musl 与未纳入范围的其他架构仍应被排除
    assert!(!platform_match(&build_entry_json(
        "linux", "aarch64", "", "musl"
    )));
    assert!(!platform_match(&build_entry_json(
        "linux", "s390x", "", "gnu"
    )));
    assert!(!platform_match(&build_entry_json(
        "darwin", "aarch64", "", "none"
    )));
    assert!(!platform_match(&build_entry_json(
        "windows", "aarch64", "", "none"
    )));
}
