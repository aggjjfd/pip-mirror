use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use pubgrub::Range;
use uv_pep440::{Version, VersionSpecifiers};

use crate::filters::{
    ParsedPackageRef, normalize_package_name, parse_package_ref,
};

use super::types::TargetEnv;

// ── dep spec helpers ──

pub type DepSpec = (String, String);

pub fn extract_extras(package_ref: &str) -> (String, HashSet<String>) {
    match parse_package_ref(package_ref) {
        Ok(parsed) => (parsed.name, parsed.extras),
        Err(_) => (package_ref.to_string(), HashSet::new()),
    }
}

/// 收集顶层包引用，按包名聚合。
///
/// 同名包可能写多条（各自带不同的 marker 或 extras），这里合并 extras 并保留
/// 首个非空版本约束；marker 的逐目标语义由 [`collect_pkg_targets`] 处理。
pub fn collect_pkg_refs(
    packages: &[String],
) -> HashMap<String, ParsedPackageRef> {
    let mut pkg_refs: HashMap<String, ParsedPackageRef> = HashMap::new();
    for pkg_ref in packages {
        let Ok(parsed) = parse_package_ref(pkg_ref) else {
            continue;
        };
        match pkg_refs.entry(parsed.name.clone()) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(parsed);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                merge_pkg_ref(slot.get_mut(), parsed);
            }
        }
    }
    pkg_refs
}

/// 合并同名包的重复条目：extras 取并集，版本约束与 marker 保留首个非空值。
fn merge_pkg_ref(existing: &mut ParsedPackageRef, incoming: ParsedPackageRef) {
    existing.extras.extend(incoming.extras);
    if existing.version_spec.is_none() {
        existing.version_spec = incoming.version_spec;
    }
    if existing.marker.is_none() {
        existing.marker = incoming.marker;
    }
}

/// 计算每个顶层包在哪些目标环境下适用。
///
/// 同名包若出现多条（例如分别带 `sys_platform == 'linux'` 与 `'win32'` 的 marker），
/// 取并集：只要任一引用对某目标求值为真，该包就在该目标下参与解析。
pub fn collect_pkg_targets(
    packages: &[String],
    targets: &[TargetEnv],
) -> Result<HashMap<String, HashSet<usize>>, String> {
    let mut applicable: HashMap<String, HashSet<usize>> = HashMap::new();
    for pkg_ref in packages {
        let parsed = parse_package_ref(pkg_ref)?;
        let indices = applicable_targets(&parsed, targets)?;
        applicable.entry(parsed.name).or_default().extend(indices);
    }
    Ok(applicable)
}

fn applicable_targets(
    parsed: &ParsedPackageRef,
    targets: &[TargetEnv],
) -> Result<HashSet<usize>, String> {
    let mut indices = HashSet::new();
    for (index, target) in targets.iter().enumerate() {
        if parsed.matches_target(target)? {
            indices.insert(index);
        }
    }
    Ok(indices)
}

pub fn bare_name(package_ref: &str) -> String {
    parse_package_ref(package_ref)
        .map(|parsed| parsed.name)
        .unwrap_or_else(|_| {
            let name =
                package_ref.split_once('[').map_or(package_ref, |(n, _)| n);
            normalize_package_name(name)
        })
}

// ── version range helpers ──

fn split_operator(s: &str) -> Option<(&str, &str)> {
    for (prefix, canonical) in &[
        (">=", ">="),
        ("<=", "<="),
        ("!=", "!="),
        ("~=", "~="),
        ("==", "=="),
        (">", ">"),
        ("<", "<"),
        ("=", "=="),
    ] {
        if let Some(rest) = s.trim().strip_prefix(prefix) {
            return Some((canonical, rest.trim()));
        }
    }
    None
}

fn bump_release(release: &[u64], idx: usize) -> Version {
    let mut parts = if idx < release.len() {
        release[..=idx].to_vec()
    } else {
        let mut v = release.to_vec();
        v.resize(idx + 1, 0);
        v
    };
    parts[idx] += 1;
    Version::from_str(
        &parts
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join("."),
    )
    .unwrap_or_else(|_| Version::new([0, 0, 0]))
}

pub fn compatible_range(ver: Version) -> Range<Version> {
    let release = ver.release();
    if release.len() >= 3 {
        let upper = bump_release(&release, release.len() - 2);
        Range::higher_than(ver).intersection(&Range::strictly_lower_than(upper))
    } else {
        let upper = bump_release(&release, 0);
        Range::higher_than(ver).intersection(&Range::strictly_lower_than(upper))
    }
}

fn op_to_range(op: &str, ver: Version) -> Range<Version> {
    match op {
        ">=" => Range::higher_than(ver),
        ">" => Range::strictly_higher_than(ver),
        "<=" => Range::lower_than(ver),
        "<" => Range::strictly_lower_than(ver),
        "==" => Range::singleton(ver),
        "~=" => compatible_range(ver),
        _ => Range::full(),
    }
}

pub fn spec_to_range(spec: &str) -> Range<Version> {
    if spec.is_empty() {
        return Range::full();
    }
    let mut range = Range::full();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((op, ver_str)) = split_operator(part) else {
            continue;
        };
        let Ok(ver) = Version::from_str(ver_str) else {
            continue;
        };
        if op == "!=" {
            range = range.intersection(
                &Range::strictly_lower_than(ver.clone())
                    .union(&Range::strictly_higher_than(ver)),
            );
            continue;
        }
        range = range.intersection(&op_to_range(op, ver));
    }
    range
}

/// 严格校验用户指定的版本约束字符串。
///
/// 直接复用 `uv_pep440::VersionSpecifiers::from_str`，确保与 `parse_package_ref`
/// 的解析规则一致，避免自定义解析出现偏差。
pub fn validate_version_spec(spec: &str) -> Result<(), String> {
    VersionSpecifiers::from_str(spec)
        .map(|_| ())
        .map_err(|err| format!("无效版本约束: {err}"))
}
