use std::collections::{BTreeMap, HashMap, HashSet};

use dashmap::DashMap;
use uv_pep440::Version;

use super::*;

/// 把顶层包版本并入各 target。
///
/// 只并入该包适用的 target：带 marker 的顶层包（如
/// `numpy; platform_machine == 'aarch64'`）不应出现在其他 target 的解里，
/// 否则那些 target 会连带挑出该包不匹配当前平台的文件。
pub(crate) fn merge_top_versions(
    params: &PlanParams<'_>,
    expanded: &mut BTreeMap<String, DashMap<String, Vec<Version>>>,
    top_versions: &HashMap<String, Vec<Version>>,
) {
    let targets = effective_targets(params);
    let pkg_targets = crate::resolver::pubgrub::collect_pkg_targets(
        params.top_packages,
        &targets,
    )
    .unwrap_or_default();
    let applicable: HashMap<String, HashSet<String>> = pkg_targets
        .iter()
        .map(|(pkg, indices)| {
            let keys = indices
                .iter()
                .filter_map(|i| targets.get(*i).map(|t| t.to_string()))
                .collect();
            (pkg.clone(), keys)
        })
        .collect();
    merge_top_versions_filtered(expanded, top_versions, &applicable);
}

/// 按 `applicable` 中的 target 键限定范围后并入顶层版本。
///
/// `applicable` 缺失的包视为适用于全部 target。
fn merge_top_versions_filtered(
    expanded: &mut BTreeMap<String, DashMap<String, Vec<Version>>>,
    top_versions: &HashMap<String, Vec<Version>>,
    applicable: &HashMap<String, HashSet<String>>,
) {
    for (pkg, versions) in top_versions {
        let scope = applicable.get(pkg);
        merge_scoped(expanded, pkg, versions, scope);
    }
}

fn merge_scoped(
    expanded: &mut BTreeMap<String, DashMap<String, Vec<Version>>>,
    pkg: &str,
    versions: &[Version],
    scope: Option<&HashSet<String>>,
) {
    let targets = expanded.iter_mut().filter(|(key, _)| in_scope(scope, key));
    for (_, per_target) in targets {
        merge_into_target(per_target, pkg, versions);
    }
}

/// `scope` 为 `None` 表示该包适用于全部 target。
fn in_scope(scope: Option<&HashSet<String>>, key: &str) -> bool {
    scope.is_none_or(|keys| keys.contains(key))
}

fn merge_into_target(
    per_target: &DashMap<String, Vec<Version>>,
    pkg: &str,
    versions: &[Version],
) {
    let mut entry = per_target.entry(pkg.to_string()).or_default();
    entry.extend(versions.iter().cloned());
    entry.sort_by(|a, b| b.cmp(a));
    entry.dedup();
}

#[cfg(test)]
mod tests {
    use super::{
        BTreeMap, DashMap, HashMap, HashSet, Version,
        merge_top_versions_filtered,
    };

    fn target_versions() -> DashMap<String, Vec<Version>> {
        DashMap::new()
    }

    fn versions(list: &[&str]) -> Vec<Version> {
        list.iter().map(|v| v.parse().unwrap()).collect()
    }

    /// 带 marker 的顶层包不应并入不适用的 target。
    #[test]
    fn test_marker_scoped_package_only_merges_into_matching_target() {
        let mut expanded = BTreeMap::new();
        expanded.insert("py3.12/linux/aarch64".to_string(), target_versions());
        expanded.insert("py3.12/linux/x86_64".to_string(), target_versions());
        expanded.insert("py3.12/win32/AMD64".to_string(), target_versions());

        let top_versions = HashMap::from([(
            "numpy".to_string(),
            versions(&["2.5.5", "2.5.4"]),
        )]);
        let applicable = HashMap::from([(
            "numpy".to_string(),
            HashSet::from(["py3.12/linux/aarch64".to_string()]),
        )]);

        merge_top_versions_filtered(&mut expanded, &top_versions, &applicable);

        let arm = expanded.get("py3.12/linux/aarch64").unwrap();
        assert_eq!(arm.get("numpy").map(|v| v.len()), Some(2));
        assert!(
            !expanded
                .get("py3.12/linux/x86_64")
                .unwrap()
                .contains_key("numpy"),
            "numpy 不应并入 linux x86_64"
        );
        assert!(
            !expanded
                .get("py3.12/win32/AMD64")
                .unwrap()
                .contains_key("numpy"),
            "numpy 不应并入 win32"
        );
    }

    /// 无 marker 的顶层包仍应并入全部 target。
    #[test]
    fn test_unscoped_package_merges_into_all_targets() {
        let mut expanded = BTreeMap::new();
        expanded.insert("py3.12/linux/aarch64".to_string(), target_versions());
        expanded.insert("py3.12/win32/AMD64".to_string(), target_versions());

        let top_versions =
            HashMap::from([("requests".to_string(), versions(&["2.34.2"]))]);

        merge_top_versions_filtered(
            &mut expanded,
            &top_versions,
            &HashMap::new(),
        );

        for key in ["py3.12/linux/aarch64", "py3.12/win32/AMD64"] {
            assert!(
                expanded.get(key).unwrap().contains_key("requests"),
                "{key} 应包含 requests"
            );
        }
    }
}
