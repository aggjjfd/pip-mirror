use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::hex_digest;
use crate::http::HttpClient;
use crate::progress::{FileStatus, ProgressHandle, SyncEvent};
use sha2::{Digest, Sha256};
use tracing::{debug, info};
use type_state_builder::TypeStateBuilder;

const UV_METADATA_URL: &str = "https://raw.githubusercontent.com/astral-sh/uv/main/crates/uv-python-managed/download-metadata.json";

const TARGET_MINORS: &[u32] = &[8, 9, 10, 11, 12];

/// Allowed (os, arch_family, libc) triplets for python-build-standalone.
const PLATFORM_TRIPLETS: &[(&str, &str, &str)] = &[
    ("windows", "x86_64", "none"),
    ("linux", "x86_64", "gnu"),
    ("linux", "aarch64", "gnu"),
];

/// Accepted x86_64 micro-architecture variants.
/// v1 = SSE2 baseline (all x86_64 CPUs).
/// v3 = AVX2 (Haswell / Broadwell+).
const ACCEPTED_ARCH_VARIANTS: &[&str] = &["v1", "v3"];

#[derive(Debug, Clone, TypeStateBuilder)]
#[builder(impl_into)]
pub struct PythonBuildEntry {
    #[builder(required)]
    pub key: String,
    #[builder(required)]
    pub url: String,
    pub sha256: Option<String>,
    #[builder(required)]
    pub filename: String,
    #[builder(default = serde_json::Value::Null)]
    pub raw: serde_json::Value,
}

/// Fetch uv's Python build metadata, filter to target platforms, keep latest build per group.
pub async fn fetch_python_builds(
    client: &HttpClient,
) -> Result<Vec<PythonBuildEntry>, Box<dyn std::error::Error>> {
    info!("获取 uv metadata: {UV_METADATA_URL}");
    let resp: serde_json::Value = client.get_json(UV_METADATA_URL).await?;
    let target_entries: Vec<_> = resp
        .as_object()
        .map(|obj| {
            obj.iter()
                .filter(|(k, v)| is_target_entry(k, v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    info!("过滤后目标条目: {}", target_entries.len());
    let latest = group_by_platform(&target_entries);
    info!("去重后最新 build: {}", latest.len());

    let entries: Vec<PythonBuildEntry> = latest
        .into_iter()
        .map(|(key, entry)| {
            let url = entry["url"].as_str().unwrap_or("").to_string();
            let filename = url
                .rfind('/')
                .map(|p| url[p + 1..].replace("%2B", "+").to_string())
                .unwrap_or_default();
            let sha256 = entry["sha256"].as_str().map(String::from);
            PythonBuildEntry::builder()
                .key(key)
                .url(url)
                .filename(filename)
                .sha256(sha256)
                .raw(entry)
                .build()
        })
        .collect();
    Ok(entries)
}

fn bail_entry(entry: &serde_json::Value) -> bool {
    let prerelease = entry
        .get("prerelease")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !prerelease.is_empty() {
        return true;
    }
    entry.get("major").and_then(|v| v.as_u64()) != Some(3)
}

fn target_minor_ok(entry: &serde_json::Value) -> bool {
    entry
        .get("minor")
        .and_then(|v| v.as_u64())
        .is_some_and(|m| TARGET_MINORS.contains(&(m as u32)))
}

fn platform_match(entry: &serde_json::Value) -> bool {
    let os = entry.get("os").and_then(|o| o.as_str()).unwrap_or("");
    let arch = entry.get("arch");
    let arch_family = arch
        .and_then(|a| a.get("family"))
        .and_then(|f| f.as_str())
        .unwrap_or("");
    let arch_variant = arch
        .and_then(|a| a.get("variant"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let libc = entry.get("libc").and_then(|l| l.as_str()).unwrap_or("");
    let os_ok = PLATFORM_TRIPLETS
        .iter()
        .any(|(o, f, l)| *o == os && *f == arch_family && *l == libc);
    let variant_ok = arch_variant.is_empty()
        || ACCEPTED_ARCH_VARIANTS.contains(&arch_variant);
    os_ok && variant_ok
}

fn is_target_entry(key: &str, entry: &serde_json::Value) -> bool {
    if bail_entry(entry) || !target_minor_ok(entry) {
        return false;
    }
    if key.contains("+debug") {
        return false;
    }
    let url = entry.get("url").and_then(|u| u.as_str()).unwrap_or("");
    url.contains("install_only_stripped") && platform_match(entry)
}

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct PlatformKey {
    minor: u64,
    os: String,
    arch_family: String,
    arch_variant: String,
    libc: String,
    build_variant: String,
}

fn group_by_platform(
    entries: &[(String, serde_json::Value)],
) -> HashMap<String, serde_json::Value> {
    let mut groups: HashMap<PlatformKey, Vec<&(String, serde_json::Value)>> =
        HashMap::new();

    for item in entries {
        let entry = &item.1;
        let Some(arch) = entry.get("arch") else {
            continue;
        };
        let arch_variant = arch
            .get("variant")
            .and_then(|v| v.as_str())
            .unwrap_or("base");
        let build_variant = entry
            .get("variant")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let key = PlatformKey {
            minor: entry.get("minor").and_then(|v| v.as_u64()).unwrap_or(0),
            os: entry
                .get("os")
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_string(),
            arch_family: arch
                .get("family")
                .and_then(|f| f.as_str())
                .unwrap_or("")
                .to_string(),
            arch_variant: arch_variant.to_string(),
            libc: entry
                .get("libc")
                .and_then(|l| l.as_str())
                .unwrap_or("")
                .to_string(),
            build_variant,
        };
        groups.entry(key).or_default().push(item);
    }
    let mut result = HashMap::new();
    for (_group_key, mut items) in groups {
        items.sort_by(|a, b| {
            let a_build =
                a.1.get("build").and_then(|v| v.as_str()).unwrap_or("");
            let b_build =
                b.1.get("build").and_then(|v| v.as_str()).unwrap_or("");
            b_build.cmp(a_build)
        });
        let best = items[0];
        result.insert(best.0.clone(), best.1.clone());
    }
    result
}

async fn should_skip_existing(dest: &Path, expected: &Option<String>) -> bool {
    if !dest.exists() {
        return false;
    }
    match expected {
        Some(e) => {
            let dest = dest.to_path_buf();
            let e = e.clone();
            match tokio::task::spawn_blocking(move || {
                crate::store::DownloadStore::hash_file(&dest)
                    .map(|a| a.to_lowercase() == e.to_lowercase())
            })
            .await
            {
                Ok(Ok(skip)) => skip,
                Ok(Err(_)) | Err(_) => false,
            }
        }
        None => true,
    }
}

fn verify_sha256(
    bytes: &[u8],
    expected: &str,
    filename: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let actual = hex_digest(hasher.finalize().as_slice());
    if actual.to_lowercase() != expected.to_lowercase() {
        return Err(format!("sha256 校验失败: {filename}").into());
    }
    Ok(())
}

async fn fetch_and_verify(
    client: &HttpClient,
    entry: &PythonBuildEntry,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let bytes = client.get_bytes(&entry.url).await?;
    if let Some(e) = &entry.sha256 {
        verify_sha256(&bytes, e, &entry.filename)?;
    }
    Ok(bytes)
}

pub async fn download_python_build(
    client: &HttpClient,
    entry: &PythonBuildEntry,
    dest_dir: &Path,
) -> Result<(PathBuf, bool), Box<dyn std::error::Error>> {
    let dest = dest_dir.join(&entry.filename);
    if should_skip_existing(&dest, &entry.sha256).await {
        return Ok((dest, false));
    }
    let bytes = fetch_and_verify(client, entry).await?;
    let tmp = dest_dir.join(format!("{}.tmp", entry.filename));
    tokio::fs::write(&tmp, &bytes).await?;
    if let Err(e) = tokio::fs::rename(&tmp, &dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("重命名失败: {e}").into());
    }
    Ok((dest, true))
}

async fn download_one_build(
    client: &HttpClient,
    entry: &PythonBuildEntry,
    dir: &Path,
    progress: &Option<ProgressHandle>,
) -> bool {
    if let Some(p) = progress {
        p.emit(SyncEvent::PhaseProgress {
            phase: "python-builds",
            current: 0,
            message: entry.filename.clone(),
        });
    }
    let result = download_python_build(client, entry, dir).await;
    let status = match &result {
        Ok((_, true)) => {
            debug!("  [OK] {}", entry.filename);
            Some(FileStatus::Downloaded)
        }
        Err(e) => {
            tracing::warn!("  [FAIL] {}: {e}", entry.filename);
            Some(FileStatus::Failed(e.to_string()))
        }
        _ => None,
    };
    if let (Some(p), Some(s)) = (progress, status) {
        p.emit(SyncEvent::FileDone {
            package: "python-builds".to_string(),
            filename: entry.filename.clone(),
            status: s,
        });
    }
    result.is_ok()
}

pub async fn download_python_builds_batch(
    client: &HttpClient,
    repo: &Path,
    workers: usize,
    progress: Option<ProgressHandle>,
) -> Result<Vec<PythonBuildEntry>, Box<dyn std::error::Error>> {
    let entries = fetch_python_builds(client).await?;
    let dir = repo.join("python-builds");
    std::fs::create_dir_all(&dir)?;

    if let Some(ref p) = progress {
        p.emit(SyncEvent::PhaseStarted {
            phase: "python-builds",
            total: Some(entries.len() as u64),
        });
    }

    use futures::{StreamExt, stream};
    let succeeded: Vec<PythonBuildEntry> = stream::iter(&entries)
        .map(|entry| {
            let dir = dir.clone();
            let progress = progress.clone();
            async move {
                download_one_build(client, entry, &dir, &progress)
                    .await
                    .then(|| entry.clone())
            }
        })
        .buffer_unordered(workers)
        .filter_map(|x| async { x })
        .collect()
        .await;

    if let Some(ref p) = progress {
        p.emit(SyncEvent::PhaseFinished {
            phase: "python-builds",
            summary: format!(
                "{} / {} 个解释器",
                succeeded.len(),
                entries.len()
            ),
        });
    }

    Ok(succeeded)
}

pub mod index;
pub use index::build_python_builds_index;

#[cfg(test)]
mod tests;
