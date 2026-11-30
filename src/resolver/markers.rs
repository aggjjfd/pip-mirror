use std::collections::HashSet;
use std::str::FromStr;

use uv_normalize::ExtraName;
use uv_pep508::MarkerTree;

use super::types::TargetEnv;
use crate::wheel_metadata::safe_requires_dist_summary;

/// A dependency parsed from a `requires_dist` line, after marker evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDependency {
    pub package_name: String,
    pub extras: HashSet<String>,
    pub version_spec: String,
}

#[derive(Debug, Clone)]
pub enum MarkerError {
    UnsupportedDirectUrl(String),
    UnsupportedMarkerKey(String),
    ParseError(String),
    MarkerEnvError(String),
}

impl std::fmt::Display for MarkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MarkerError::UnsupportedDirectUrl(s) => {
                write!(f, "direct URL/path requirement not supported: {}", s)
            }
            MarkerError::UnsupportedMarkerKey(s) => {
                write!(f, "unsupported marker key in requirement: {}", s)
            }
            MarkerError::ParseError(s) => {
                write!(f, "failed to parse requirement: {}", s)
            }
            MarkerError::MarkerEnvError(s) => {
                write!(f, "failed to build marker environment: {}", s)
            }
        }
    }
}

impl std::error::Error for MarkerError {}

/// Check whether a marker expression uses any unsupported keys.
fn marker_uses_unsupported_keys(marker: &uv_pep508::MarkerTree) -> bool {
    if let Some(s) = marker.try_to_string() {
        let lower = s.to_lowercase();
        lower.contains("platform_release") || lower.contains("platform_version")
    } else {
        false
    }
}

struct RequirementParts {
    package_name: String,
    extras: HashSet<String>,
    version_spec: String,
    marker: MarkerTree,
}

fn parse_requirement_parts(
    line: &str,
) -> Result<RequirementParts, MarkerError> {
    let (requirement, marker) = split_requirement_and_marker(line);
    let requirement = requirement.trim();
    if requirement.is_empty() {
        return Err(MarkerError::ParseError(safe_requires_dist_summary(line)));
    }
    if requirement.contains('@') {
        return Err(MarkerError::UnsupportedDirectUrl(
            safe_requires_dist_summary(line),
        ));
    }

    let (name, remainder) = split_name_and_rest(requirement);
    if name.is_empty() {
        return Err(MarkerError::ParseError(safe_requires_dist_summary(line)));
    }
    let (extras, version_spec) = parse_extras_and_spec(remainder, line)?;

    Ok(RequirementParts {
        package_name: normalize_name(name),
        extras,
        version_spec: normalize_version_spec(version_spec)?,
        marker: parse_marker(marker)?,
    })
}

fn split_requirement_and_marker(line: &str) -> (&str, Option<&str>) {
    match line.split_once(';') {
        Some((requirement, marker)) => (requirement, Some(marker)),
        None => (line, None),
    }
}

fn split_name_and_rest(requirement: &str) -> (&str, &str) {
    let name_end = requirement
        .char_indices()
        .find(|(_, ch)| is_name_delimiter(*ch))
        .map_or(requirement.len(), |(index, _)| index);
    (&requirement[..name_end], &requirement[name_end..])
}

fn is_name_delimiter(ch: char) -> bool {
    ch.is_ascii_whitespace()
        || matches!(ch, '[' | '(' | '<' | '>' | '=' | '!' | '~' | '@')
}

fn parse_extras_and_spec<'a>(
    remainder: &'a str,
    line: &str,
) -> Result<(HashSet<String>, &'a str), MarkerError> {
    let remainder = remainder.trim_start();
    if !remainder.starts_with('[') {
        return Ok((HashSet::new(), remainder));
    }
    let Some(end) = remainder.find(']') else {
        return Err(MarkerError::ParseError(safe_requires_dist_summary(line)));
    };
    let extras = remainder[1..end]
        .split(',')
        .map(str::trim)
        .filter(|extra| !extra.is_empty())
        .map(str::to_string)
        .collect();
    Ok((extras, remainder[end + 1..].trim_start()))
}

fn normalize_version_spec(spec: &str) -> Result<String, MarkerError> {
    let spec = strip_wrapping_parens(spec)?;
    let spec = super::normalize_legacy_wildcards(spec.trim());
    Ok(spec
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", "))
}

fn strip_wrapping_parens(spec: &str) -> Result<&str, MarkerError> {
    let trimmed = spec.trim();
    if !trimmed.starts_with('(') {
        return Ok(trimmed);
    }
    let Some(stripped) =
        trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
    else {
        return Err(MarkerError::ParseError(
            crate::wheel_metadata::safe_requires_dist_summary(trimmed),
        ));
    };
    Ok(stripped.trim())
}

fn parse_marker(marker: Option<&str>) -> Result<MarkerTree, MarkerError> {
    let Some(marker) =
        marker.map(str::trim).filter(|marker| !marker.is_empty())
    else {
        return Ok(MarkerTree::TRUE);
    };
    MarkerTree::from_str(marker)
        .map_err(|error| MarkerError::ParseError(error.message.to_string()))
}

fn evaluate_marker(
    marker: &uv_pep508::MarkerTree,
    target_env: &TargetEnv,
    active_extras: &HashSet<String>,
) -> Result<bool, MarkerError> {
    if marker_uses_unsupported_keys(marker) {
        return Err(MarkerError::UnsupportedMarkerKey(
            marker.try_to_string().unwrap_or_default(),
        ));
    }
    let marker_env = target_env
        .to_marker_env()
        .map_err(|e| MarkerError::MarkerEnvError(e.to_string()))?;
    let extra_set: Vec<ExtraName> = active_extras
        .iter()
        .filter_map(|e| e.parse().ok())
        .collect();
    Ok(marker.evaluate(&marker_env, &extra_set))
}

/// Parse a single `requires_dist` line and evaluate it against the target
/// environment and active extras.
///
/// Returns `Ok(None)` if the marker evaluates to false for this target.
/// Returns `Ok(Some(ParsedDependency))` if the dependency applies.
/// Returns `Err` for unsupported constructs (direct URL, unsupported marker
/// keys).
pub fn parse_dependency_line(
    line: &str,
    active_extras: &HashSet<String>,
    target_env: &TargetEnv,
) -> Result<Option<ParsedDependency>, MarkerError> {
    let requirement = parse_requirement_parts(line)?;

    // No marker: always applies.
    if requirement.marker.is_true() {
        return Ok(Some(ParsedDependency {
            package_name: requirement.package_name,
            extras: requirement.extras,
            version_spec: requirement.version_spec,
        }));
    }

    if !evaluate_marker(&requirement.marker, target_env, active_extras)? {
        return Ok(None);
    }

    Ok(Some(ParsedDependency {
        package_name: requirement.package_name,
        extras: requirement.extras,
        version_spec: requirement.version_spec,
    }))
}

/// Parse a full `requires_dist` list against the target environment and active
/// extras, returning only dependencies that apply.
pub fn parse_requires_dist(
    lines: &[String],
    active_extras: &HashSet<String>,
    target_env: &TargetEnv,
) -> Result<Vec<ParsedDependency>, MarkerError> {
    let mut deps = Vec::new();
    for line in lines {
        if let Some(dep) =
            parse_dependency_line(line, active_extras, target_env)?
        {
            deps.push(dep);
        }
    }
    Ok(deps)
}

/// 依赖排除规则：包名模式列表，支持 `*` 通配（如 `nvidia-*`）。
///
/// 匹配在归一化后的包名上进行，因此大小写与 `-`/`_` 差异不影响结果。
#[derive(Debug, Clone, Default)]
pub struct ExcludePatterns {
    patterns: Vec<String>,
}

impl ExcludePatterns {
    pub fn new<I, S>(patterns: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self {
            patterns: patterns
                .into_iter()
                .map(|p| normalize_name(p.as_ref()))
                .filter(|p| !p.is_empty())
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// 包名是否命中任一模式。
    pub fn matches(&self, package: &str) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        let name = normalize_name(package);
        self.patterns.iter().any(|p| glob_matches(p, &name))
    }
}

/// 只支持 `*` 的简单通配匹配。
///
/// 包名场景下模式几乎都是 `前缀*` 或全等，用递归按 `*` 切段即可，无需完整的
/// 通配算法。
fn glob_matches(pattern: &str, text: &str) -> bool {
    let Some((head, tail)) = pattern.split_once('*') else {
        return pattern == text;
    };
    if !text.starts_with(head) {
        return false;
    }
    let rest = &text[head.len()..];
    if tail.is_empty() {
        return true;
    }
    // 尾部若无通配，直接后缀比对；否则尝试每个可能的分割点。
    if !tail.contains('*') {
        return rest.ends_with(tail);
    }
    (0..=rest.len())
        .filter(|&i| rest.is_char_boundary(i))
        .any(|i| glob_matches(tail, &rest[i..]))
}

/// Normalize a package name to lowercase with hyphens (PEP 503 style).
fn normalize_name(name: &str) -> String {
    let bare = name.split_once('[').map_or(name, |(n, _)| n);
    crate::filters::normalize_package_name(bare)
}

#[cfg(test)]
mod exclude_tests {
    use super::ExcludePatterns;

    #[test]
    fn test_exact_match() {
        let ex = ExcludePatterns::new(["numpy"]);
        assert!(ex.matches("numpy"));
        assert!(ex.matches("NumPy"));
        assert!(!ex.matches("numpy-base"));
    }

    #[test]
    fn test_prefix_wildcard() {
        let ex = ExcludePatterns::new(["nvidia-*"]);
        assert!(ex.matches("nvidia-cudnn-cu13"));
        assert!(ex.matches("nvidia-cublas"));
        assert!(!ex.matches("cudnn"));
    }

    #[test]
    fn test_normalized_names() {
        // 配置里写 Python 风格下划线，包名用连字符，两者应视为同一个包。
        let ex = ExcludePatterns::new(["PySide6_Addons"]);
        assert!(ex.matches("pyside6-addons"));
    }

    #[test]
    fn test_cuda_like_pattern_set() {
        let ex = ExcludePatterns::new([
            "nvidia-*", "cuda-*", "cuda_*", "triton", "triton-*",
        ]);
        for name in [
            "nvidia-cudnn-cu13",
            "nvidia-nccl-cu13",
            "cuda-toolkit",
            "cuda-bindings",
            "triton",
            "triton-ascend",
        ] {
            assert!(ex.matches(name), "{name} 应被排除");
        }
        for name in ["torch", "numpy", "transformers", "torch-npu"] {
            assert!(!ex.matches(name), "{name} 不应被排除");
        }
    }

    #[test]
    fn test_empty_is_noop() {
        let ex = ExcludePatterns::default();
        assert!(ex.is_empty());
        assert!(!ex.matches("nvidia-cudnn-cu13"));
    }
}
