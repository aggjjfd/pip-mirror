use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use dashmap::DashMap;
use futures::{StreamExt, stream};
use tracing::{debug, info};
use uv_pep440::Version;

use crate::config::MirrorSpec;
use crate::downloader::{
    Downloadable, DownloadableItem, PrefetchedFiles, RemoteFile,
};
use crate::filters::{ParsedPackageRef, ResolvedFile};
use crate::http::HttpClient;
use crate::progress::{ProgressHandle, SyncEvent};

use super::eligibility::ParsedDepsCacheKey;
use super::error::ResolveError;
use super::markers::ParsedDependency;
use super::metadata::MetadataCache;
use super::pubgrub::{bare_name, collect_pkg_refs, spec_to_range};
use super::resolve::{build_solve_jobs, solve_all_targets};
use super::solve::SolveResult;
use super::solve_cache::{SolveCaches, SolveResultCache};
use super::types::TargetEnv;

mod expand;
use expand::expand_solved_versions;

pub struct PlanParams<'a> {
    pub top_packages: &'a [String],
    pub pypi_urls: &'a [MirrorSpec],
    pub top_versions_per_package: usize,
    pub adjacent_versions_per_side: usize,
    pub allow_prerelease: bool,
    pub include_source: bool,
    pub linux_max_glibc: &'a str,
    pub resolve_workers: usize,
    pub metadata_workers: usize,
    pub sdist_workers: usize,
    pub sdist_cache_dir: &'a std::path::Path,
    /// 依赖排除规则（来自 `exclude_packages`）。
    pub exclude: crate::resolver::markers::ExcludePatterns,
    pub targets: Vec<TargetEnv>,
    pub version_specs: &'a HashMap<String, Option<String>>,
}

#[derive(Debug)]
pub struct DependencyPlan {
    pub planned_files: Vec<DownloadableItem>,
    pub prefetched_files: PrefetchedFiles,
    pub solved_versions: DashMap<String, Vec<Version>>,
}

pub async fn build_dependency_plan(
    params: &PlanParams<'_>,
    client: &HttpClient,
    progress: Option<ProgressHandle>,
) -> Result<DependencyPlan, ResolveError> {
    let (plan, solution_count) =
        build_dependency_plan_inner(params, client, &progress).await?;

    if let Some(ref p) = progress {
        p.emit(SyncEvent::PhaseFinished {
            phase: "resolve",
            summary: format!(
                "{} 个解，{} 个文件",
                solution_count,
                plan.planned_files.len()
            ),
        });
    }

    Ok(plan)
}

fn pkg_refs_to_extras(
    pkg_refs: HashMap<String, ParsedPackageRef>,
) -> HashMap<String, HashSet<String>> {
    pkg_refs
        .into_iter()
        .map(|(name, parsed)| (name, parsed.extras))
        .collect()
}

fn build_cache(params: &PlanParams<'_>, client: &HttpClient) -> MetadataCache {
    let primary =
        crate::config::mirror::pick_version_metadata_mirror(params.pypi_urls);
    MetadataCache::new(client.clone(), primary, params.metadata_workers)
        .with_sdist_cache(
            params.sdist_cache_dir.to_path_buf(),
            params.sdist_workers,
        )
}

fn emit_phase_started(progress: &Option<ProgressHandle>, job_count: usize) {
    if let Some(p) = progress {
        p.emit(SyncEvent::PhaseStarted {
            phase: "resolve",
            total: Some(job_count as u64),
        });
    }
}

/// 解析生效的目标集合：未配置时回退到内置的全量组合。
fn effective_targets(params: &PlanParams<'_>) -> Vec<TargetEnv> {
    if params.targets.is_empty() {
        TargetEnv::all_resolution_targets()
    } else {
        params.targets.clone()
    }
}

async fn build_dependency_plan_inner(
    params: &PlanParams<'_>,
    client: &HttpClient,
    progress: &Option<ProgressHandle>,
) -> Result<(DependencyPlan, usize), ResolveError> {
    let cache = build_cache(params, client);
    let top_versions = collect_top_versions(params, &cache).await?;
    let pkg_extras = pkg_refs_to_extras(collect_pkg_refs(params.top_packages));
    let targets = effective_targets(params);
    let pkg_targets =
        super::pubgrub::collect_pkg_targets(params.top_packages, &targets)
            .map_err(ResolveError::Config)?;

    let jobs =
        build_solve_jobs(&top_versions, &pkg_extras, &pkg_targets, &targets);
    emit_phase_started(progress, jobs.len());

    let solve_cache = Arc::new(SolveResultCache::new());
    let parsed_deps_cache: Arc<
        DashMap<ParsedDepsCacheKey, Vec<ParsedDependency>>,
    > = Arc::new(DashMap::new());
    let caches = SolveCaches::builder()
        .meta(&cache)
        .solve(&*solve_cache)
        .parsed(&*parsed_deps_cache)
        .build();
    let all_solutions =
        solve_all_targets(params, &caches, &jobs, progress).await?;
    let plan = build_plan_from_solutions(
        params,
        &cache,
        &top_versions,
        &all_solutions,
    )
    .await?;

    info!(
        "依赖规划完成: {} 个解，{} 个文件",
        all_solutions.len(),
        plan.planned_files.len()
    );
    Ok((plan, all_solutions.len()))
}

async fn build_plan_from_solutions(
    params: &PlanParams<'_>,
    cache: &MetadataCache,
    top_versions: &HashMap<String, Vec<Version>>,
    all_solutions: &[(Arc<TargetEnv>, SolveResult)],
) -> Result<DependencyPlan, ResolveError> {
    let mut expanded = expand_solved_versions(
        all_solutions,
        cache,
        params.adjacent_versions_per_side,
        params.allow_prerelease,
        params.metadata_workers,
    )
    .await?;
    merge_top_versions(&mut expanded, top_versions);
    let targets = effective_targets(params);
    let planned_files =
        collect_planned_files(params, cache, &expanded, &targets).await?;
    let prefetched_files = super::build_requires::collect_prefetched_sdists(
        cache,
        &planned_files,
        params.include_source,
        params.sdist_workers,
    )
    .await?;
    Ok(DependencyPlan {
        planned_files,
        prefetched_files,
        solved_versions: merge_expanded(&expanded),
    })
}

/// 把按 target 分层的版本表压回单一映射（供依赖图谱展示使用）。
fn merge_expanded(
    expanded: &BTreeMap<String, DashMap<String, Vec<Version>>>,
) -> DashMap<String, Vec<Version>> {
    let merged: DashMap<String, Vec<Version>> = DashMap::new();
    for per_target in expanded.values() {
        for entry in per_target {
            let mut slot = merged.entry(entry.key().clone()).or_default();
            slot.extend(entry.value().iter().cloned());
            slot.sort_by(|a, b| b.cmp(a));
            slot.dedup();
        }
    }
    merged
}

pub(crate) fn select_top_versions(
    versions: Vec<Version>,
    max_versions: usize,
    allow_prerelease: bool,
) -> Vec<Version> {
    let filtered = versions
        .into_iter()
        .filter(|v| allow_prerelease || !v.any_prerelease());
    if max_versions == 0 {
        filtered.collect()
    } else {
        filtered.take(max_versions).collect()
    }
}

pub(crate) fn filter_versions_by_spec(
    all_versions: Vec<Version>,
    package: &str,
    version_specs: &HashMap<String, Option<String>>,
) -> Result<Vec<Version>, ResolveError> {
    let Some(Some(spec)) = version_specs.get(package) else {
        return Ok(all_versions);
    };
    let range = spec_to_range(spec);
    let filtered: Vec<_> = all_versions
        .into_iter()
        .filter(|v| range.contains(v))
        .collect();
    if filtered.is_empty() {
        return Err(ResolveError::NoMatchingVersion {
            package: package.to_string(),
            spec: spec.clone(),
        });
    }
    Ok(filtered)
}

async fn collect_top_versions(
    params: &PlanParams<'_>,
    cache: &MetadataCache,
) -> Result<HashMap<String, Vec<Version>>, ResolveError> {
    let results = stream::iter(params.top_packages.iter())
        .map(|package_ref| async move {
            let package = bare_name(package_ref);
            let all_versions = cache.get_all_versions(&package).await?;
            let candidates = filter_versions_by_spec(
                all_versions,
                &package,
                params.version_specs,
            )?;
            let selected = select_top_versions(
                candidates,
                params.top_versions_per_package,
                params.allow_prerelease,
            );
            debug!("顶层包 {}: 选定 {} 个版本", package, selected.len());
            Ok::<_, ResolveError>((package, selected))
        })
        .buffer_unordered(params.resolve_workers)
        .collect::<Vec<_>>()
        .await;
    let mut top_versions =
        results.into_iter().collect::<Result<Vec<_>, _>>()?;
    top_versions.sort_by(|(l, _), (r, _)| l.cmp(r));
    Ok(top_versions.into_iter().collect())
}

fn merge_top_versions(
    expanded: &mut BTreeMap<String, DashMap<String, Vec<Version>>>,
    top_versions: &HashMap<String, Vec<Version>>,
) {
    for (pkg, versions) in top_versions {
        for per_target in expanded.values_mut() {
            merge_into_target(per_target, pkg, versions);
        }
    }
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

async fn collect_planned_files(
    params: &PlanParams<'_>,
    cache: &MetadataCache,
    expanded: &BTreeMap<String, DashMap<String, Vec<Version>>>,
    targets: &[TargetEnv],
) -> Result<Vec<DownloadableItem>, ResolveError> {
    let results = stream::iter(build_file_jobs(expanded, targets))
        .map(|(index, package, version, target)| async move {
            let files = cache.get_version_files(&package, &version).await?;
            Ok::<_, ResolveError>((
                index,
                crate::filters::select_files_for_version(
                    &files,
                    std::slice::from_ref(&target),
                    params.include_source,
                    params.linux_max_glibc,
                ),
            ))
        })
        .buffer_unordered(params.metadata_workers)
        .collect::<Vec<_>>()
        .await;
    let mut collected = results.into_iter().collect::<Result<Vec<_>, _>>()?;
    collected.sort_by_key(|(i, _)| *i);
    let mut planned_files: Vec<_> = collected
        .into_iter()
        .flat_map(|(_, s)| s)
        .map(|rf| DownloadableItem::Remote(resolved_file_to_remote(rf)))
        .collect();
    planned_files.sort_by(|l, r| l.filename().cmp(r.filename()));
    planned_files.dedup_by(|l, r| l.filename() == r.filename());
    Ok(planned_files)
}

/// 按 target 展开成 (序号, 包名, 版本, 目标环境) 的任务列表。
///
/// 同一包在不同 target 下可能有不同版本集合，必须逐个 target 单独挑选文件，
/// 否则只在 aarch64 出现的传递依赖会被误判为全平台适用。
fn build_file_jobs(
    expanded: &BTreeMap<String, DashMap<String, Vec<Version>>>,
    targets: &[TargetEnv],
) -> Vec<(usize, String, Version, TargetEnv)> {
    let mut jobs = Vec::new();
    for target in targets {
        let Some(per_target) = expanded.get(&target.to_string()) else {
            continue;
        };
        append_target_jobs(&mut jobs, per_target, target);
    }
    jobs
}

fn append_target_jobs(
    jobs: &mut Vec<(usize, String, Version, TargetEnv)>,
    per_target: &DashMap<String, Vec<Version>>,
    target: &TargetEnv,
) {
    let mut pkgs: Vec<_> = per_target
        .iter()
        .map(|e| (e.key().clone(), e.value().clone()))
        .collect();
    pkgs.sort_by(|(l, _), (r, _)| l.cmp(r));
    for (pkg, versions) in pkgs {
        for ver in versions {
            jobs.push((jobs.len(), pkg.clone(), ver, target.clone()));
        }
    }
}

pub(crate) fn resolved_file_to_remote(rf: ResolvedFile) -> RemoteFile {
    RemoteFile::builder()
        .filename(rf.filename)
        .url(rf.url)
        .package_name(rf.package_name)
        .version(rf.version)
        .sha256(rf.sha256)
        .size(rf.size)
        .yanked(rf.yanked)
        .build()
}
