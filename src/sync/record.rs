use std::path::Path;

use futures::{StreamExt, stream};

use crate::downloader::{Downloadable, DownloadableItem};
use crate::store::DownloadStore;

struct RecordData {
    filename: String,
    package_name: String,
    version: String,
    sha256: String,
    size: Option<i64>,
    yanked: Option<String>,
}

pub async fn record_download_results(
    repo: &Path,
    result: &crate::downloader::DownloadResult,
    hash_workers: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let hash_workers = hash_workers.max(1);
    let records_data = stream::iter(result.downloaded.iter())
        .map(|fi| {
            let dest = fi.dest_path(repo);
            let yanked = fi.yanked().map(String::from);
            async move {
                let sha256 = hash_file_async(&dest, fi.sha256()).await;
                let size = tokio::fs::metadata(&dest)
                    .await
                    .ok()
                    .map(|m| m.len() as i64);
                RecordData {
                    filename: fi.filename().to_string(),
                    package_name: fi.package_name().to_string(),
                    version: fi.version().to_string(),
                    sha256,
                    size,
                    yanked,
                }
            }
        })
        .buffer_unordered(hash_workers)
        .collect::<Vec<_>>()
        .await;

    let db_path = repo.join(".store.db");
    let store = DownloadStore::open(&db_path)?;

    insert_records_batch(&store, &records_data);

    record_skipped_files(&store, repo, &result.skipped, hash_workers).await;

    for (fi, err) in &result.failed {
        tracing::warn!(
            "  [FAIL] {} {}: {}",
            fi.package_name(),
            fi.filename(),
            err
        );
    }
    Ok(())
}

async fn record_skipped_files(
    store: &DownloadStore,
    repo: &Path,
    skipped: &[DownloadableItem],
    hash_workers: usize,
) {
    let missing = match store.filter_missing_files(skipped) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!("查询 skipped 文件失败: {e}");
            return;
        }
    };

    let records_data: Vec<_> = stream::iter(missing)
        .map(|fi| {
            let dest = fi.dest_path(repo);
            let yanked = fi.yanked().map(String::from);
            async move { try_hash_file(dest, fi, yanked).await }
        })
        .buffer_unordered(hash_workers)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .flatten()
        .collect();

    insert_records_batch(store, &records_data);
}

async fn try_hash_file(
    dest: std::path::PathBuf,
    fi: DownloadableItem,
    yanked: Option<String>,
) -> Option<RecordData> {
    if !dest.exists() {
        return None;
    }
    let sha256 = hash_file_async(&dest, fi.sha256()).await;
    let size = tokio::fs::metadata(&dest)
        .await
        .ok()
        .map(|m| m.len() as i64);
    Some(RecordData {
        filename: fi.filename().to_string(),
        package_name: fi.package_name().to_string(),
        version: fi.version().to_string(),
        sha256,
        size,
        yanked,
    })
}

async fn hash_file_async(dest: &Path, known_sha256: Option<&str>) -> String {
    match known_sha256 {
        Some(h) => h.to_string(),
        None => {
            let dest = dest.to_path_buf();
            let hr = tokio::task::spawn_blocking(move || {
                DownloadStore::hash_file(&dest)
            })
            .await;
            DownloadStore::handle_hash_result(hr)
        }
    }
}

fn insert_records_batch(store: &DownloadStore, records_data: &[RecordData]) {
    let records: Vec<crate::store::FileRecord> = records_data
        .iter()
        .map(|r| crate::store::FileRecord {
            filename: &r.filename,
            package_name: &r.package_name,
            version: &r.version,
            sha256: &r.sha256,
            size: r.size,
            yanked: r.yanked.as_deref(),
        })
        .collect();

    if let Err(e) = store.add_files_batch(&records) {
        tracing::warn!("批量写入 .store.db 失败: {e}");
    }
}
