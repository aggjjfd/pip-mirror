use std::collections::HashSet;

use pip_mirror::filters::{ParsedPackageRef, parse_package_ref};
use pip_mirror::resolver::pubgrub;
use pip_mirror::resolver::types::TargetEnv;
use uv_pep440::Version;

fn no_extras() -> HashSet<String> {
    HashSet::new()
}

fn linux_target() -> TargetEnv {
    TargetEnv::test_env("linux", "x86_64", "3.12")
}

// ── pubgrub helpers ──

#[test]
fn test_parse_package_ref_bare_name() {
    let parsed = parse_package_ref("numpy").unwrap();
    assert_eq!(
        parsed,
        ParsedPackageRef {
            name: "numpy".to_string(),
            extras: HashSet::new(),
            version_spec: None,
            marker: None,
        }
    );
}

#[test]
fn test_parse_package_ref_extras_only() {
    let parsed = parse_package_ref("markitdown[pptx,docx]").unwrap();
    assert_eq!(
        parsed,
        ParsedPackageRef {
            name: "markitdown".to_string(),
            extras: HashSet::from(["pptx".to_string(), "docx".to_string(),]),
            version_spec: None,
            marker: None,
        }
    );
}

#[test]
fn test_parse_package_ref_version_only() {
    let parsed = parse_package_ref("numpy==2.5.0").unwrap();
    assert_eq!(
        parsed,
        ParsedPackageRef {
            name: "numpy".to_string(),
            extras: HashSet::new(),
            version_spec: Some("==2.5.0".to_string()),
            marker: None,
        }
    );
}

#[test]
fn test_parse_package_ref_extras_and_version() {
    let parsed = parse_package_ref("geopandas[all]==5.0.0").unwrap();
    assert_eq!(
        parsed,
        ParsedPackageRef {
            name: "geopandas".to_string(),
            extras: HashSet::from(["all".to_string()]),
            version_spec: Some("==5.0.0".to_string()),
            marker: None,
        }
    );
}

#[test]
fn test_parse_package_ref_range() {
    let parsed = parse_package_ref("numpy>=1.20,<2.0").unwrap();
    assert_eq!(
        parsed,
        ParsedPackageRef {
            name: "numpy".to_string(),
            extras: HashSet::new(),
            // uv_pep440 规范化后会在逗号后保留一个空格。
            version_spec: Some(">=1.20, <2.0".to_string()),
            marker: None,
        }
    );
}

#[test]
fn test_parse_package_ref_accepts_space_in_version_spec() {
    // 改为 PEP 508 解析后，操作符两侧的空格合法。
    let parsed = parse_package_ref("numpy == 2.5.0").unwrap();
    assert_eq!(parsed.name, "numpy");
    assert_eq!(parsed.version_spec.as_deref(), Some("==2.5.0"));
}

#[test]
fn test_parse_package_ref_rejects_invalid_version() {
    assert!(parse_package_ref("numpy==abc").is_err());
}

#[test]
fn test_parse_package_ref_rejects_unclosed_bracket() {
    assert!(parse_package_ref("numpy[all").is_err());
}

#[test]
fn test_extract_extras_with_version_spec() {
    let (name, extras) = pubgrub::extract_extras("geopandas[all]==5.0.0");
    assert_eq!(name, "geopandas");
    assert_eq!(extras, HashSet::from(["all".to_string()]));
}

#[test]
fn test_extract_extras_no_brackets() {
    let (name, extras) = pubgrub::extract_extras("requests");
    assert_eq!(name, "requests");
    assert!(extras.is_empty());
}

#[test]
fn test_extract_extras_single() {
    let (name, extras) = pubgrub::extract_extras("markitdown[pptx]");
    assert_eq!(name, "markitdown");
    assert_eq!(extras, HashSet::from(["pptx".to_string()]));
}

#[test]
fn test_extract_extras_multi() {
    let (name, extras) = pubgrub::extract_extras("markitdown[pptx,docx,xls]");
    assert_eq!(name, "markitdown");
    assert_eq!(
        extras,
        HashSet::from([
            "pptx".to_string(),
            "docx".to_string(),
            "xls".to_string()
        ])
    );
}

#[test]
fn test_extract_extras_strips_whitespace() {
    let (name, extras) = pubgrub::extract_extras("pkg[a, b , c]");
    assert_eq!(name, "pkg");
    assert_eq!(
        extras,
        HashSet::from(["a".to_string(), "b".to_string(), "c".to_string()])
    );
}

#[test]
fn test_bare_name() {
    assert_eq!(pubgrub::bare_name("requests"), "requests");
    assert_eq!(pubgrub::bare_name("markitdown[pptx]"), "markitdown");
    assert_eq!(pubgrub::bare_name("numpy==2.5.0"), "numpy");
    assert_eq!(pubgrub::bare_name("numpy>=1.20,<2.0"), "numpy");
    assert_eq!(pubgrub::bare_name("geopandas[all]==5.0.0"), "geopandas");
}

#[test]
fn test_compatible_range_single_segment_has_upper_bound() {
    let v1: Version = "1.0.0".parse().unwrap();
    let v2: Version = "2.0.0".parse().unwrap();
    let range = pubgrub::compatible_range(v1.clone());
    assert!(range.contains(&v1));
    assert!(!range.contains(&v2));
}

#[test]
fn test_compatible_range_two_segment() {
    let v15: Version = "1.5".parse().unwrap();
    let v16: Version = "1.6.0".parse().unwrap();
    let v20: Version = "2.0.0".parse().unwrap();
    let v14: Version = "1.4.0".parse().unwrap();
    let range = pubgrub::compatible_range(v15.clone());
    assert!(range.contains(&v15));
    assert!(range.contains(&v16));
    assert!(!range.contains(&v14));
    assert!(!range.contains(&v20));
}

#[test]
fn test_compatible_range_three_segment() {
    let v123: Version = "1.2.3".parse().unwrap();
    let v130: Version = "1.3.0".parse().unwrap();
    let v124: Version = "1.2.4".parse().unwrap();
    let v121: Version = "1.2.1".parse().unwrap();
    let v200: Version = "2.0.0".parse().unwrap();
    let range = pubgrub::compatible_range(v123.clone());
    assert!(range.contains(&v123));
    assert!(range.contains(&v124));
    assert!(!range.contains(&v121));
    assert!(!range.contains(&v130));
    assert!(!range.contains(&v200));
}

// ── markers ──

#[test]
fn test_parse_dependency_line_simple() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep =
        parse_dependency_line("requests>=2.0", &no_extras(), &linux_target())
            .unwrap()
            .unwrap();
    assert_eq!(dep.package_name, "requests");
    assert_eq!(dep.version_spec, ">=2.0");
}

#[test]
fn test_parse_dependency_line_no_marker() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line("numpy", &no_extras(), &linux_target())
        .unwrap()
        .unwrap();
    assert_eq!(dep.package_name, "numpy");
    assert!(dep.version_spec.is_empty());
}

#[test]
fn test_parse_dependency_line_platform_linux_kept() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line(
        "inotify>=0.2; sys_platform == 'linux'",
        &no_extras(),
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_some());
    assert_eq!(dep.unwrap().package_name, "inotify");
}

#[test]
fn test_parse_dependency_line_platform_win32_skipped_on_linux() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line(
        "pypiwin32; sys_platform == 'win32'",
        &no_extras(),
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_none());
}

#[test]
fn test_parse_dependency_line_machine_x86_64_kept() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line(
        "cryptography; platform_machine == 'x86_64'",
        &no_extras(),
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_some());
}

#[test]
fn test_parse_dependency_line_machine_arm64_skipped() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line(
        "pyobjc; platform_machine == 'arm64'",
        &no_extras(),
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_none());
}

#[test]
fn test_parse_dependency_line_python_version_match() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line(
        "numpy>=1.26; python_version >= '3.12'",
        &no_extras(),
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_some());
    assert_eq!(dep.unwrap().package_name, "numpy");
}

#[test]
fn test_parse_dependency_line_normalizes_legacy_wildcard_specifier() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep =
        parse_dependency_line("click (>=7.*)", &no_extras(), &linux_target())
            .unwrap()
            .unwrap();
    assert_eq!(dep.package_name, "click");
    assert_eq!(dep.version_spec, ">=7");
}

#[test]
fn test_parse_dependency_line_python_version_no_match() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let dep = parse_dependency_line(
        "numpy>=1.24; python_version < '3.12'",
        &no_extras(),
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_none());
}

#[test]
fn test_parse_dependency_line_extra_match() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let extras = HashSet::from(["pptx".to_string()]);
    let dep = parse_dependency_line(
        "python-pptx>=0.6.21; extra == 'pptx'",
        &extras,
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_some());
    assert_eq!(dep.unwrap().package_name, "python-pptx");
}

#[test]
fn test_parse_dependency_line_extra_no_match() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let extras = HashSet::from(["pdf".to_string()]);
    let dep = parse_dependency_line(
        "python-pptx>=0.6.21; extra == 'pptx'",
        &extras,
        &linux_target(),
    )
    .unwrap();
    assert!(dep.is_none());
}

#[test]
fn test_parse_dependency_line_direct_url_rejected() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let result = parse_dependency_line(
        "requests @ https://example.com/requests.whl",
        &no_extras(),
        &linux_target(),
    );
    assert!(result.is_err());
}

#[test]
fn test_parse_dependency_line_direct_url_does_not_leak_credentials() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    let err = parse_dependency_line(
        "requests @ https://user:pass@example.com/requests.whl?token=secret",
        &no_extras(),
        &linux_target(),
    )
    .expect_err("should fail")
    .to_string();
    assert!(
        !err.contains("user:pass"),
        "error leaked credentials: {err}"
    );
    assert!(!err.contains("token=secret"), "error leaked token: {err}");
    assert!(
        err.contains("example.com/requests.whl"),
        "error should keep safe URL for context: {err}"
    );
}

#[test]
fn test_parse_requires_dist_multiple_lines() {
    use pip_mirror::resolver::markers::parse_requires_dist;
    let lines = vec![
        "requests>=2.0".to_string(),
        "numpy>=1.20.0,<2.0".to_string(),
        "pywin32; sys_platform == 'win32'".to_string(),
    ];
    let deps =
        parse_requires_dist(&lines, &no_extras(), &linux_target()).unwrap();
    assert_eq!(deps.len(), 2);
    assert_eq!(deps[0].package_name, "requests");
    assert_eq!(deps[1].package_name, "numpy");
}

#[test]
fn test_parse_requires_dist_direct_url_is_error() {
    use pip_mirror::resolver::markers::parse_requires_dist;

    let lines = vec![
        "requests>=2.0".to_string(),
        "demo @ https://example.com/demo.whl".to_string(),
    ];
    let result = parse_requires_dist(&lines, &no_extras(), &linux_target());
    assert!(result.is_err());
}

#[test]
fn test_parse_dependency_line_parse_error_does_not_leak_credentials() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    // Missing closing ']' causes ParseError; the line contains credentials.
    let err = parse_dependency_line(
        "pkg[extra @ https://user:pass@example.com/foo.whl?token=secret",
        &no_extras(),
        &linux_target(),
    )
    .expect_err("should fail")
    .to_string();
    assert!(
        !err.contains("user:pass"),
        "error leaked credentials: {err}"
    );
    assert!(!err.contains("token=secret"), "error leaked token: {err}");
}

#[test]
fn test_parse_dependency_line_marker_error_does_not_leak_credentials() {
    use pip_mirror::resolver::markers::parse_dependency_line;
    // Invalid marker syntax with an embedded credential URL.
    let err = parse_dependency_line(
        "requests; @ https://user:pass@example.com/foo.whl?token=secret",
        &no_extras(),
        &linux_target(),
    )
    .expect_err("should fail")
    .to_string();
    assert!(
        !err.contains("user:pass"),
        "error leaked credentials: {err}"
    );
    assert!(!err.contains("token=secret"), "error leaked token: {err}");
}

// ── types / target env ──

#[test]
fn test_target_env_display() {
    let t = linux_target();
    assert_eq!(t.to_string(), "py3.12/linux/x86_64");
}

#[test]
fn test_target_to_marker_env_ok() {
    let t = linux_target();
    assert!(t.to_marker_env().is_ok());
}

// ── spec_to_range ──

#[test]
fn test_spec_to_range_empty_is_full() {
    let range = pubgrub::spec_to_range("");
    let v: Version = "1.0.0".parse().unwrap();
    assert!(range.contains(&v));
}

#[test]
fn test_spec_to_range_gte() {
    let range = pubgrub::spec_to_range(">=1.0.0");
    let v1: Version = "1.0.0".parse().unwrap();
    let v2: Version = "0.9.0".parse().unwrap();
    assert!(range.contains(&v1));
    assert!(!range.contains(&v2));
}

#[test]
fn test_spec_to_range_comma() {
    let range = pubgrub::spec_to_range(">=1.0.0,<2.0.0");
    let v1: Version = "1.5.0".parse().unwrap();
    let v2: Version = "2.0.0".parse().unwrap();
    let v0: Version = "0.5.0".parse().unwrap();
    assert!(range.contains(&v1));
    assert!(!range.contains(&v2));
    assert!(!range.contains(&v0));
}

// ── 顶层 packages 的 marker 语义 ──

fn win_target() -> TargetEnv {
    TargetEnv::test_env("windows", "x64", "3.12")
}

fn aarch64_target() -> TargetEnv {
    TargetEnv::test_env("linux", "aarch64", "3.12")
}

#[test]
fn test_package_ref_marker_parsed() {
    let parsed = parse_package_ref("pywin32; sys_platform == 'win32'").unwrap();
    assert_eq!(parsed.name, "pywin32");
    assert!(parsed.marker.is_some(), "marker should be captured");
    assert!(parsed.version_spec.is_none());
}

#[test]
fn test_package_ref_without_marker_has_none() {
    let parsed = parse_package_ref("numpy").unwrap();
    assert!(parsed.marker.is_none());
}

#[test]
fn test_package_ref_marker_matches_only_its_target() {
    let parsed = parse_package_ref("pywin32; sys_platform == 'win32'").unwrap();
    assert!(parsed.matches_target(&win_target()).unwrap());
    assert!(!parsed.matches_target(&linux_target()).unwrap());
}

#[test]
fn test_package_ref_marker_distinguishes_architectures() {
    let parsed =
        parse_package_ref("numpy; platform_machine == 'aarch64'").unwrap();
    assert!(parsed.matches_target(&aarch64_target()).unwrap());
    assert!(!parsed.matches_target(&linux_target()).unwrap());
}

#[test]
fn test_package_ref_without_marker_matches_all_targets() {
    let parsed = parse_package_ref("requests").unwrap();
    for target in [linux_target(), win_target(), aarch64_target()] {
        assert!(parsed.matches_target(&target).unwrap());
    }
}

#[test]
fn test_collect_pkg_targets_unions_distinct_markers() {
    let packages = vec![
        "pywin32; sys_platform == 'win32'".to_string(),
        "pywin32; sys_platform == 'linux'".to_string(),
    ];
    let targets = vec![linux_target(), win_target()];
    let map = pubgrub::collect_pkg_targets(&packages, &targets).unwrap();
    let indices = map.get("pywin32").expect("pywin32 should be present");
    assert!(indices.contains(&0), "linux target index should apply");
    assert!(indices.contains(&1), "windows target index should apply");
}

#[test]
fn test_collect_pkg_targets_restricts_to_matching_target() {
    let packages = vec!["pywin32; sys_platform == 'win32'".to_string()];
    let targets = vec![linux_target(), win_target()];
    let map = pubgrub::collect_pkg_targets(&packages, &targets).unwrap();
    let indices = map.get("pywin32").expect("pywin32 should be present");
    assert!(!indices.contains(&0), "linux target must not apply");
    assert!(indices.contains(&1), "windows target must apply");
}

#[test]
fn test_collect_pkg_refs_merges_duplicate_entries() {
    let packages =
        vec!["numpy[extra1]".to_string(), "numpy[extra2]".to_string()];
    let refs = pubgrub::collect_pkg_refs(&packages);
    let numpy = refs.get("numpy").expect("numpy present");
    assert!(numpy.extras.contains("extra1"));
    assert!(numpy.extras.contains("extra2"));
}
