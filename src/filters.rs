use std::collections::HashSet;
use std::str::FromStr;

use crate::resolver::types::TargetEnv;
use uv_distribution_filename::WheelFilename;
use uv_platform_tags::{Tags, TagsOptions};

pub mod file;
pub use file::ResolvedFile;

/// 为某个目标环境构造 uv 的兼容标签集合。
///
/// 这是一个纯函数式结果：同一 `(platform, python_version, max_glibc)` 反复调用开销不小，
/// 因此在 `select_files_for_version` 这类批量路径上由调用方缓存。
pub fn compatible_tags_for_target(
    target: &TargetEnv,
    max_glibc: &str,
) -> Option<Tags> {
    let (major, minor) = parse_python_minor(target.python_version())?;
    let platform = target.to_uv_platform(max_glibc);
    Tags::from_env(
        platform,
        (major, minor),
        "cpython",
        (major, minor),
        TagsOptions {
            manylinux_compatible: true,
            is_cross: true,
            ..Default::default()
        },
    )
    .ok()
}

fn parse_python_minor(version: &str) -> Option<(u8, u8)> {
    let mut parts = version.split('.');
    let major: u8 = parts.next()?.parse().ok()?;
    let minor: u8 = parts.next()?.parse().ok()?;
    Some((major, minor))
}

fn wheel_filename(filename: &str) -> Option<WheelFilename> {
    match WheelFilename::from_str(filename) {
        Ok(wheel) => Some(wheel),
        Err(err) => {
            tracing::debug!("无法解析 wheel 文件名 `{filename}`: {err}");
            None
        }
    }
}

/// 判断 wheel 是否属于本工具支持的目标平台家族。
///
/// 只做平台家族层面的粗筛：接受任何架构的 manylinux / linux、Windows 与纯 Python
/// wheel。musllinux、macOS 等不在同步范围内。具体架构与 glibc 上限的精确匹配由
/// [`wheel_is_installable_for_target`] 按目标判断，因此 aarch64 不会被提前丢弃。
pub fn is_accepted_wheel(filename: &str) -> bool {
    let Some(wheel) = wheel_filename(filename) else {
        return false;
    };
    wheel
        .platform_tags()
        .iter()
        .any(|tag| tag.is_any() || tag.is_windows() || is_glibc_linux_tag(tag))
}

/// 是否属于 glibc Linux（manylinux / 裸 linux），排除 musllinux。
fn is_glibc_linux_tag(tag: &uv_platform_tags::PlatformTag) -> bool {
    tag.is_linux()
        && !matches!(tag, uv_platform_tags::PlatformTag::Musllinux { .. })
}

/// Check whether a wheel is acceptable under a custom glibc limit.
pub fn is_accepted_wheel_with_glibc(filename: &str, _max_glibc: &str) -> bool {
    is_accepted_wheel(filename)
}

pub fn is_pure_python_wheel(filename: &str) -> bool {
    wheel_filename(filename)
        .is_some_and(|wheel| wheel.platform_tags().iter().any(|t| t.is_any()))
}

/// 判断 wheel 是否覆盖某个目标标识（如 `linux_aarch64`、`win_amd64`）。
///
/// 只看平台族与架构，不涉及 glibc 上限。
pub fn wheel_matches_target_id(filename: &str, target: &str) -> bool {
    let Some(wheel) = wheel_filename(filename) else {
        return false;
    };
    wheel
        .platform_tags()
        .iter()
        .any(|tag| tag.is_any() || tag_matches_target_id(tag, target))
}

fn tag_matches_target_id(
    tag: &uv_platform_tags::PlatformTag,
    target: &str,
) -> bool {
    match target {
        "linux_x86_64" => tag.is_linux() && tag.is_x86_64(),
        "linux_aarch64" => tag.is_linux() && tag.is_arm(),
        "linux_x86" => tag.is_linux() && tag.is_x86(),
        "win_amd64" => matches!(tag, uv_platform_tags::PlatformTag::WinAmd64),
        "win32" => matches!(tag, uv_platform_tags::PlatformTag::Win32),
        _ => false,
    }
}

pub fn is_source_distribution(filename: &str) -> bool {
    filename.ends_with(".tar.gz")
        || filename.ends_with(".zip")
        || filename.ends_with(".tar.bz2")
        || filename.ends_with(".tar.xz")
}

pub fn sdist_fallback_allowed(
    files: &[ResolvedFile],
    include_source: bool,
) -> bool {
    include_source && files.iter().any(|f| is_source_distribution(&f.filename))
}

fn push_normalized(result: &mut String, ch: char, prev_was_sep: &mut bool) {
    let lc = ch.to_ascii_lowercase();
    if lc == '_' || lc == '.' || lc == '-' {
        if !*prev_was_sep {
            *prev_was_sep = true;
        }
        return;
    }
    if *prev_was_sep && !result.is_empty() {
        result.push('-');
    }
    result.push(lc);
    *prev_was_sep = false;
}

pub fn normalize_package_name(name: &str) -> String {
    let bare = name.split_once('[').map_or(name, |(n, _)| n);
    let mut result = String::with_capacity(bare.len());
    let mut prev_was_sep = true;
    for ch in bare.chars() {
        push_normalized(&mut result, ch, &mut prev_was_sep);
    }
    result
}

pub fn wheel_is_installable_for_target(
    filename: &str,
    target: &TargetEnv,
    max_glibc: &str,
) -> bool {
    let Some(tags) = compatible_tags_for_target(target, max_glibc) else {
        return false;
    };
    let Some(wheel) = wheel_filename(filename) else {
        return false;
    };
    wheel.is_compatible(&tags)
}

pub fn version_is_installable_for_target(
    files: &[ResolvedFile],
    target: &TargetEnv,
    include_source: bool,
    max_glibc: &str,
) -> bool {
    files.iter().any(|file| {
        file.filename.ends_with(".whl")
            && wheel_is_installable_for_target(
                &file.filename,
                target,
                max_glibc,
            )
    }) || sdist_fallback_allowed(files, include_source)
}

// ── file selection helpers ──

fn wheel_is_download_candidate(
    fi: &ResolvedFile,
    targets: &[TargetEnv],
    max_glibc: &str,
) -> bool {
    fi.filename.ends_with(".whl")
        && targets.iter().any(|target| {
            wheel_is_installable_for_target(&fi.filename, target, max_glibc)
        })
}

/// Select files for a single package@version under the given policy.
///
/// Returns the kept wheels; if no wheel is kept and `include_source` is true,
/// falls back to the sdist.
pub fn select_files_for_version(
    files: &[ResolvedFile],
    targets: &[TargetEnv],
    include_source: bool,
    max_glibc: &str,
) -> Vec<ResolvedFile> {
    let mut kept_wheels = Vec::new();
    for fi in files {
        if wheel_is_download_candidate(fi, targets, max_glibc) {
            kept_wheels.push(fi.clone());
        }
    }

    if !kept_wheels.is_empty() {
        // Deduplicate by filename (a wheel may have multiple tags).
        let mut seen = HashSet::new();
        kept_wheels.retain(|fi| seen.insert(fi.filename.clone()));
        return kept_wheels;
    }

    if !include_source {
        return Vec::new();
    }
    if sdist_fallback_allowed(files, include_source) {
        return files
            .iter()
            .filter(|f| is_source_distribution(&f.filename))
            .cloned()
            .collect();
    }
    Vec::new()
}

/// 解析后的包引用：归一化名称、extras、可选版本约束与可选环境标记。
///
/// 直接基于 `uv_pep508::Requirement` 解析，与 `pyproject.toml` 的 PEP 508 语义一致：
/// 支持 `name[extras]specifier` 与 `; marker`，且不再要求版本约束中禁止空格。
#[derive(Debug, Clone)]
pub struct ParsedPackageRef {
    pub name: String,
    pub extras: HashSet<String>,
    pub version_spec: Option<String>,
    /// 环境标记；`None` 表示无条件适用。
    pub marker: Option<uv_pep508::MarkerTree>,
}

impl PartialEq for ParsedPackageRef {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.extras == other.extras
            && self.version_spec == other.version_spec
            && self.marker.as_ref().and_then(|m| m.try_to_string())
                == other.marker.as_ref().and_then(|m| m.try_to_string())
    }
}

impl Eq for ParsedPackageRef {}

impl ParsedPackageRef {
    /// 该引用在给定目标环境下是否适用。
    ///
    /// 无 marker 时恒为真；marker 无法构造目标环境时返回错误。
    pub fn matches_target(&self, target: &TargetEnv) -> Result<bool, String> {
        let Some(marker) = &self.marker else {
            return Ok(true);
        };
        if marker.is_true() {
            return Ok(true);
        }
        let env = target
            .to_marker_env()
            .map_err(|e| format!("无法构造目标环境: {e}"))?;
        Ok(marker.evaluate(&env, &[]))
    }
}

/// 解析配置中的包引用字符串。
///
/// 支持格式：
/// - `numpy`
/// - `markitdown[pptx,docx]`
/// - `numpy==2.5.0`
/// - `numpy>=1.20,<2.0`
/// - `pywin32; sys_platform == 'win32'`
/// - `numpy[all]>=1.20; platform_machine == 'x86_64'`
pub fn parse_package_ref(raw: &str) -> Result<ParsedPackageRef, String> {
    if raw.is_empty() {
        return Err("包引用不能为空".to_string());
    }
    let requirement: uv_pep508::Requirement<uv_pep508::VerbatimUrl> =
        raw.parse().map_err(
            |e: uv_pep508::Pep508Error<uv_pep508::VerbatimUrl>| e.to_string(),
        )?;
    reject_direct_url(&requirement, raw)?;

    Ok(ParsedPackageRef {
        name: requirement.name.to_string(),
        extras: requirement.extras.iter().map(|e| e.to_string()).collect(),
        version_spec: version_spec_of(&requirement),
        marker: marker_of(&requirement),
    })
}

fn reject_direct_url(
    requirement: &uv_pep508::Requirement<uv_pep508::VerbatimUrl>,
    raw: &str,
) -> Result<(), String> {
    if matches!(
        requirement.version_or_url,
        Some(uv_pep508::VersionOrUrl::Url(_))
    ) {
        return Err(format!(
            "包引用 `{raw}` 包含直接 URL；如需指定 whl，请使用 `{{ url = \"...\" }}` 表格式"
        ));
    }
    Ok(())
}

fn version_spec_of(
    requirement: &uv_pep508::Requirement<uv_pep508::VerbatimUrl>,
) -> Option<String> {
    match &requirement.version_or_url {
        Some(uv_pep508::VersionOrUrl::VersionSpecifier(spec)) => {
            Some(spec.to_string())
        }
        _ => None,
    }
}

fn marker_of(
    requirement: &uv_pep508::Requirement<uv_pep508::VerbatimUrl>,
) -> Option<uv_pep508::MarkerTree> {
    if requirement.marker.is_true() {
        None
    } else {
        Some(requirement.marker)
    }
}
