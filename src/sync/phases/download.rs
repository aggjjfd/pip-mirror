use std::path::Path;

use tracing::info;

use crate::config::Config;
use crate::downloader::{
    BatchDownloader, DownloadPolicy, DownloadResult, Downloadable,
    DownloadableItem, PrefetchedFiles,
};
use crate::http::HttpClient;
use crate::progress::{ProgressHandle, SyncEvent};
use crate::resolver::plan::DependencyPlan;
use crate::store::DownloadStore;
use crate::sync::pipeline::SyncError;

pub struct DownloadPhase;

impl DownloadPhase {
    pub async fn run(
        config: &Config,
        client: &HttpClient,
        plan: &DependencyPlan,
        dry_run: bool,
        progress: Option<ProgressHandle>,
    ) -> Result<DownloadResult, SyncError> {
        let repo = &config.repository_dir;
        let (pending, prefetched, store) =
            prepare_pending_files(repo, plan, &progress)?;

        if dry_run {
            log_dry_run(&pending);
            return Ok(DownloadResult::default());
        }

        let policy = DownloadPolicy {
            include_source: config.include_source,
            workers: config.download_workers,
        };
        let downloader = BatchDownloader::new(
            client.clone(),
            repo,
            store,
            policy,
            progress.clone(),
        );
        let result = downloader.download(&pending, &prefetched).await;

        crate::sync::phases::emit_phase_finished(
            &progress,
            "download",
            format!(
                "下载 {}，跳过 {}，失败 {}",
                result.downloaded.len(),
                result.skipped.len(),
                result.failed.len()
            ),
        );

        Ok(result)
    }
}

fn prepare_pending_files(
    repo: &Path,
    plan: &DependencyPlan,
    progress: &Option<ProgressHandle>,
) -> Result<
    (
        Vec<DownloadableItem>,
        PrefetchedFiles,
        Option<DownloadStore>,
    ),
    SyncError,
> {
    let planned_count = plan.planned_files.len();
    let store = open_store(repo)?;
    let pending = if let Some(s) = &store {
        s.filter_missing_files(&plan.planned_files)
            .map_err(|e| SyncError::Other(Box::new(e)))?
    } else {
        plan.planned_files.clone()
    };
    let prefetched = filter_prefetched_for_pending(
        pending.as_slice(),
        &plan.prefetched_files,
    );
    log_pending_files(pending.len(), planned_count);
    if let Some(p) = progress {
        p.emit(SyncEvent::PhaseProgress {
            phase: "download",
            current: pending.len() as u64,
            message: format!(
                "已过滤 {} 个已有文件",
                planned_count.saturating_sub(pending.len())
            ),
        });
    }
    Ok((pending, prefetched, store))
}

fn open_store(repo: &Path) -> Result<Option<DownloadStore>, SyncError> {
    let db_path = repo.join(".store.db");
    if !db_path.exists() {
        return Ok(None);
    }
    Ok(Some(
        DownloadStore::open(&db_path)
            .map_err(|e| SyncError::Other(Box::new(e)))?,
    ))
}

fn log_pending_files(pending_count: usize, planned_count: usize) {
    info!(
        "计划下载 {} 个文件，已过滤 {} 个已有文件",
        pending_count,
        planned_count.saturating_sub(pending_count)
    );
}

fn filter_prefetched_for_pending(
    pending: &[DownloadableItem],
    prefetched_files: &PrefetchedFiles,
) -> PrefetchedFiles {
    let mut result = PrefetchedFiles::new();
    for file in pending {
        let key =
            (file.package_name().to_string(), file.filename().to_string());
        if let Some(bytes) = prefetched_files.get(&key) {
            result.insert(key, bytes.clone());
        }
    }
    result
}

fn log_dry_run(pending: &[DownloadableItem]) {
    let total_bytes: u64 = pending.iter().filter_map(|fi| fi.size()).sum();
    let sized = pending.iter().filter(|fi| fi.size().is_some()).count();
    info!(
        "Dry-run 依赖解析完成，待下载文件清单（{} 个，{}）：",
        pending.len(),
        format_bytes(total_bytes)
    );
    if sized < pending.len() {
        info!(
            "  注意：{} 个文件缺少大小信息，总体积为部分统计",
            pending.len() - sized
        );
    }
    for fi in pending {
        let size = match fi.size() {
            Some(bytes) => format_bytes(bytes),
            None => "?".to_string(),
        };
        // 体积放在最后，便于按列排序或直接 awk 求和。
        info!(
            "  {}  {}  {}  {}",
            fi.package_name(),
            fi.version(),
            fi.filename(),
            size
        );
    }
}

/// 人类可读的字节数。
fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::format_bytes;

    #[test]
    fn test_format_bytes_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }
}
