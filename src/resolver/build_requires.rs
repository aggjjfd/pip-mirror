use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use futures::{StreamExt, stream};
use uv_pep440::Version;

use crate::downloader::{DownloadableItem, PrefetchedFile, PrefetchedFiles};
use crate::http::HttpClient;

use super::error::ResolveError;
use super::metadata::MetadataCache;
use super::metadata_types::MetadataError;
pub use super::sdist::download_sdist_to;
use super::sdist::{cache_file_path, extract_pyproject_from_sdist};

const SDIST_KIND: &str = "sdist";

#[derive(Debug, Clone)]
pub struct PrefetchedSdist {
    pub filename: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct BuildRequiresProbe {
    #[allow(dead_code)]
    pub requirements: Vec<String>,
    pub prefetched_sdist: Option<PrefetchedSdist>,
}

struct SdistCandidate {
    filename: String,
    url: String,
}

pub async fn probe_build_requires_from_version_json(
    client: &HttpClient,
    version_json: &serde_json::Value,
    cache_dir: &Path,
) -> Result<BuildRequiresProbe, String> {
    let Some(candidate) = find_sdist_candidate(version_json) else {
        return Ok(empty_probe());
    };
    let path = cache_file_path(cache_dir, &candidate.filename)?;
    download_sdist_to(client, &candidate.url, &path).await?;
    let prefetched = PrefetchedSdist {
        filename: candidate.filename.clone(),
        path,
    };
    let Some(pyproject) =
        extract_pyproject_from_sdist(&prefetched.path, &candidate.filename)?
    else {
        return Ok(BuildRequiresProbe {
            requirements: Vec::new(),
            prefetched_sdist: Some(prefetched),
        });
    };
    let requirements = parse_build_requires_from_pyproject(&pyproject)?;
    Ok(BuildRequiresProbe {
        requirements,
        prefetched_sdist: Some(prefetched),
    })
}

fn empty_probe() -> BuildRequiresProbe {
    BuildRequiresProbe {
        requirements: Vec::new(),
        prefetched_sdist: None,
    }
}

fn find_sdist_candidate(
    version_json: &serde_json::Value,
) -> Option<SdistCandidate> {
    let urls = version_json.get("urls")?.as_array()?;
    for entry in urls {
        let kind = entry.get("packagetype").and_then(|v| v.as_str());
        if kind != Some(SDIST_KIND) {
            continue;
        }
        let filename = entry.get("filename").and_then(|v| v.as_str())?;
        let url = entry.get("url").and_then(|v| v.as_str())?;
        return Some(SdistCandidate {
            filename: filename.to_string(),
            url: url.to_string(),
        });
    }
    None
}

fn parse_build_requires_from_pyproject(
    pyproject_text: &str,
) -> Result<Vec<String>, String> {
    let table: toml::Table = pyproject_text
        .parse()
        .map_err(|e| format!("解析 pyproject.toml 失败: {e}"))?;
    let array = extract_build_system_requires(&table)?;
    collect_string_items(&array)
}

fn extract_build_system_requires(
    table: &toml::Table,
) -> Result<Vec<toml::Value>, String> {
    let Some(build_system) = table.get("build-system") else {
        return Ok(Vec::new());
    };
    let build_system = build_system
        .as_table()
        .ok_or_else(|| "build-system 不是表".to_string())?;
    let requires = build_system
        .get("requires")
        .ok_or_else(|| "build-system.requires 缺失".to_string())?;
    requires
        .as_array()
        .map(|a| a.to_vec())
        .ok_or_else(|| "build-system.requires 不是数组".to_string())
}

fn collect_string_items(items: &[toml::Value]) -> Result<Vec<String>, String> {
    let mut result = Vec::with_capacity(items.len());
    for item in items {
        let line = item.as_str().ok_or_else(|| {
            "build-system.requires 存在非字符串项".to_string()
        })?;
        result.push(line.to_string());
    }
    Ok(result)
}

#[derive(Clone)]
pub(crate) struct PlannedSdist {
    pub package: String,
    pub version: Version,
}

async fn prefetch_one_sdist(
    cache: &MetadataCache,
    job: &PlannedSdist,
) -> Result<Option<((String, String), PrefetchedFile)>, ResolveError> {
    let package = job.package.clone();
    let result = handle_planned_sdist(cache, job).await?;
    Ok(result.map(|p| ((package, p.filename), PrefetchedFile::Path(p.path))))
}

pub(crate) async fn collect_prefetched_sdists(
    cache: &MetadataCache,
    planned_files: &[DownloadableItem],
    include_source: bool,
    sdist_workers: usize,
) -> Result<PrefetchedFiles, ResolveError> {
    if !include_source {
        return Ok(HashMap::new());
    }
    let jobs = collect_planned_sdist_jobs(planned_files);
    if jobs.is_empty() {
        return Ok(HashMap::new());
    }
    let results = stream::iter(jobs)
        .map(|job| async move { prefetch_one_sdist(cache, &job).await })
        .buffer_unordered(sdist_workers.max(1))
        .collect::<Vec<_>>()
        .await;
    let mut prefetched = HashMap::new();
    for (key, file) in results
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
    {
        prefetched.insert(key, file);
    }
    Ok(prefetched)
}

fn collect_planned_sdist_jobs(
    planned_files: &[DownloadableItem],
) -> Vec<PlannedSdist> {
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    for file in planned_files {
        let Some(remote) = file.as_remote() else {
            continue;
        };
        if !crate::filters::is_source_distribution(&remote.filename) {
            continue;
        }
        let Ok(version) = remote.version.parse::<Version>() else {
            tracing::warn!(
                "  ! 无法解析 sdist 版本，跳过 build requires 解析: {}@{}",
                remote.package_name,
                remote.version
            );
            continue;
        };
        if !seen.insert((remote.package_name.clone(), version.clone())) {
            continue;
        }
        jobs.push(PlannedSdist {
            package: remote.package_name.clone(),
            version,
        });
    }
    jobs
}

async fn handle_planned_sdist(
    cache: &MetadataCache,
    job: &PlannedSdist,
) -> Result<Option<PrefetchedSdist>, ResolveError> {
    match cache
        .get_build_requires_probe(&job.package, &job.version)
        .await
    {
        Ok(probe) => Ok(probe.prefetched_sdist.clone()),
        Err(MetadataError::SdistBuildRequires { detail, .. }) => {
            tracing::warn!(
                "  ! {}@{} 解析源码包编译依赖失败，已跳过: {}",
                job.package,
                job.version,
                detail
            );
            Ok(None)
        }
        // 版本在索引中不存在：跳过该 sdist 的编译依赖探测即可。
        Err(MetadataError::VersionNotFound { package, version }) => {
            tracing::debug!(
                "  {}@{} 在索引中不存在，跳过 build requires 探测",
                package,
                version
            );
            Ok(None)
        }
        Err(err) => {
            tracing::warn!(
                "  ! {}@{} 获取源码包编译依赖失败，已跳过: {}",
                job.package,
                job.version,
                err
            );
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_build_requires_with_tool_table_only() {
        let content = "[tool.black]\nline-length = 88\n";
        let requires = parse_build_requires_from_pyproject(content).unwrap();
        assert!(requires.is_empty());
    }

    #[test]
    fn test_parse_build_requires_with_comment_only() {
        let content = "# SPDX-FileCopyrightText: 2023 Example\n";
        let requires = parse_build_requires_from_pyproject(content).unwrap();
        assert!(requires.is_empty());
    }

    #[test]
    fn test_parse_build_requires_with_empty_build_system_table() {
        let content = "[build-system]\n";
        let err = parse_build_requires_from_pyproject(content).unwrap_err();
        assert!(
            err.contains("build-system.requires 缺失"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_build_requires_with_normal_build_system() {
        let content = r#"
[build-system]
requires = ["setuptools", "wheel"]
build-backend = "setuptools.build_meta"
"#;
        let requires = parse_build_requires_from_pyproject(content).unwrap();
        assert_eq!(requires, vec!["setuptools", "wheel"]);
    }

    #[test]
    fn test_parse_build_requires_requires_not_array() {
        let content = r#"
[build-system]
requires = "setuptools"
"#;
        let err = parse_build_requires_from_pyproject(content).unwrap_err();
        assert!(
            err.contains("build-system.requires 不是数组"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_build_requires_non_string_item() {
        let content = r#"
[build-system]
requires = ["setuptools", 123]
"#;
        let err = parse_build_requires_from_pyproject(content).unwrap_err();
        assert!(
            err.contains("build-system.requires 存在非字符串项"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_build_requires_invalid_toml() {
        let content = "[build-system";
        let err = parse_build_requires_from_pyproject(content).unwrap_err();
        assert!(
            err.contains("解析 pyproject.toml 失败"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_parse_build_requires_build_system_not_table() {
        let content = "build-system = \"setuptools\"\n";
        let err = parse_build_requires_from_pyproject(content).unwrap_err();
        assert!(
            err.contains("build-system 不是表"),
            "unexpected error: {err}"
        );
    }
}
