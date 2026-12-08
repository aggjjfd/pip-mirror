use crate::downloader::{Downloadable, RemoteFile};
use crate::filters::ResolvedFile;

use super::*;

pub(crate) async fn collect_planned_files(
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
