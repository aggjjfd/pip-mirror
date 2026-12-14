use std::sync::Arc;

use dashmap::DashMap;
use uv_pep440::Version;

use super::metadata_types::{
    MetadataError, PackageIndex, VersionMetadata, collect_files_by_version,
};
use crate::filters::ResolvedFile;
use crate::http::{HttpClient, HttpError};

type InFlight<T> =
    Arc<tokio::sync::Mutex<Option<Result<Arc<T>, MetadataError>>>>;

async fn get_or_fetch<T, Fut, F>(
    shared: &InFlight<T>,
    fetch: F,
) -> Result<Arc<T>, MetadataError>
where
    Fut: std::future::Future<Output = Result<T, MetadataError>>,
    F: FnOnce() -> Fut,
{
    {
        let guard = shared.lock().await;
        if let Some(ref result) = *guard {
            return result.clone();
        }
    }

    let mut guard = shared.lock().await;
    if let Some(ref result) = *guard {
        return result.clone();
    }

    let result = fetch().await;
    let arc_result = result.map(Arc::new);
    *guard = Some(arc_result.clone());
    arc_result
}

fn map_http_err(
    e: HttpError,
    package: &str,
    version: Option<&str>,
) -> MetadataError {
    match e {
        HttpError::Json { source, .. } => MetadataError::Json {
            package: package.to_string(),
            version: version.map(String::from),
            msg: source,
        },
        HttpError::Http { status, .. } => MetadataError::Http {
            package: package.to_string(),
            version: version.map(String::from),
            status,
            source: format!("HTTP {}", status),
        },
        _ => MetadataError::Http {
            package: package.to_string(),
            version: version.map(String::from),
            status: 0,
            source: e.to_string(),
        },
    }
}

/// Shared cache for package and version metadata, with in-flight deduplication.
pub struct MetadataCache {
    http: HttpClient,
    primary: crate::config::MirrorSpec,
    sem: tokio::sync::Semaphore,
    sdist_sem: tokio::sync::Semaphore,
    sdist_cache_dir: std::path::PathBuf,
    package_index: DashMap<String, InFlight<PackageIndex>>,
    version_metadata: DashMap<(String, Version), InFlight<VersionMetadata>>,
    build_requires: DashMap<
        (String, Version),
        InFlight<super::build_requires::BuildRequiresProbe>,
    >,
}

impl MetadataCache {
    pub fn new(
        client: HttpClient,
        primary: crate::config::MirrorSpec,
        metadata_workers: usize,
        sdist_workers: usize,
    ) -> Self {
        Self {
            http: client,
            primary,
            sem: tokio::sync::Semaphore::new(metadata_workers.max(1)),
            sdist_sem: tokio::sync::Semaphore::new(sdist_workers.max(1)),
            sdist_cache_dir: std::env::temp_dir()
                .join("pip-mirror-sdist-cache"),
            package_index: DashMap::new(),
            version_metadata: DashMap::new(),
            build_requires: DashMap::new(),
        }
    }

    pub fn with_sdist_cache(
        mut self,
        cache_dir: std::path::PathBuf,
        sdist_workers: usize,
    ) -> Self {
        self.sdist_cache_dir = cache_dir;
        self.sdist_sem = tokio::sync::Semaphore::new(sdist_workers.max(1));
        self
    }

    /// Return all versions for a package (newest first).
    pub async fn get_all_versions(
        &self,
        pkg: &str,
    ) -> Result<Vec<Version>, MetadataError> {
        let index = self.get_package_index(pkg).await?;
        Ok(index.versions.clone())
    }

    /// Return files for a specific package@version.
    pub async fn get_version_files(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<Vec<ResolvedFile>, MetadataError> {
        let index = self.get_package_index(pkg).await?;
        Ok(index.files_by_version.get(ver).cloned().unwrap_or_default())
    }

    /// Return requires_dist for a specific package@version.
    pub async fn get_requires_dist(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<Vec<String>, MetadataError> {
        let meta = self.get_version_metadata(pkg, ver).await?;
        Ok(meta.requires_dist.clone())
    }

    /// Return requires_python for a specific package@version.
    pub async fn get_requires_python(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<Option<String>, MetadataError> {
        let meta = self.get_version_metadata(pkg, ver).await?;
        Ok(meta.requires_python.clone())
    }

    /// Return full PackageIndex for a package.
    pub async fn get_package_index(
        &self,
        pkg: &str,
    ) -> Result<Arc<PackageIndex>, MetadataError> {
        let normalized = crate::filters::normalize_package_name(pkg);
        let shared = self
            .package_index
            .entry(normalized.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None)))
            .clone();
        get_or_fetch(&shared, || self.fetch_package_index(&normalized)).await
    }

    /// Return VersionMetadata for a specific package@version.
    pub async fn get_version_metadata(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<Arc<VersionMetadata>, MetadataError> {
        let normalized = crate::filters::normalize_package_name(pkg);
        let key = (normalized.clone(), ver.clone());
        let shared = self
            .version_metadata
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None)))
            .clone();
        get_or_fetch(&shared, || self.fetch_version_metadata(&normalized, ver))
            .await
    }
}

impl MetadataCache {
    async fn fetch_package_index(
        &self,
        pkg: &str,
    ) -> Result<PackageIndex, MetadataError> {
        let url = self.primary.package_index_url(pkg);
        let _permit = self.sem.acquire().await.expect("semaphore not closed");
        let json = match self.http.get_json(&url).await {
            Ok(json) => json,
            // 与 uv 一致：包在索引中不存在（404）不是致命错误，而是"该包没有任何
            // 可用版本"。这样依赖里误写的包名（如 `requestes`）只会让该依赖解
            // 不可用，求解器可以继续回溯其它版本。
            Err(HttpError::Http { status: 404, .. }) => {
                tracing::debug!(
                    "包 {} 在索引中不存在（404），视为无可用版本",
                    pkg
                );
                return Ok(PackageIndex {
                    versions: Vec::new(),
                    files_by_version: Default::default(),
                });
            }
            Err(e) => return Err(map_http_err(e, pkg, None)),
        };

        let releases = json
            .get("releases")
            .and_then(|r| r.as_object())
            .ok_or_else(|| MetadataError::MissingField {
                package: pkg.to_string(),
                field: "releases".to_string(),
            })?;

        let files_by_version = collect_files_by_version(releases, pkg);

        let mut versions: Vec<Version> =
            files_by_version.keys().cloned().collect();
        versions.sort_by(|a, b| b.cmp(a));

        Ok(PackageIndex {
            versions,
            files_by_version,
        })
    }

    async fn fetch_version_metadata(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<VersionMetadata, MetadataError> {
        let ver_str = ver.to_string();
        let Some(url) = self.primary.version_json_url(pkg, &ver_str) else {
            return Err(MetadataError::NoVersionMetadataMirror {
                package: pkg.to_string(),
                version: ver_str,
            });
        };
        let _permit = self.sem.acquire().await.expect("semaphore not closed");
        let json = match self.http.get_json(&url).await {
            Ok(json) => json,
            // 版本在索引中不存在：视为该候选不可用，让调用方跳过而非中止。
            Err(HttpError::Http { status: 404, .. }) => {
                return Err(MetadataError::VersionNotFound {
                    package: pkg.to_string(),
                    version: ver_str,
                });
            }
            Err(e) => {
                return Err(map_http_err(e, pkg, Some(&ver_str)));
            }
        };

        let info =
            json.get("info")
                .ok_or_else(|| MetadataError::MissingField {
                    package: pkg.to_string(),
                    field: "info".to_string(),
                })?;

        let requires_dist = info
            .get("requires_dist")
            .and_then(|r| r.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        let requires_python = info
            .get("requires_python")
            .and_then(|r| r.as_str())
            .map(String::from);

        Ok(VersionMetadata {
            requires_dist,
            requires_python,
        })
    }

    pub(crate) async fn get_build_requires_probe(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<Arc<super::build_requires::BuildRequiresProbe>, MetadataError>
    {
        let normalized = crate::filters::normalize_package_name(pkg);
        let key = (normalized.clone(), ver.clone());
        let shared = self
            .build_requires
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None)))
            .clone();
        get_or_fetch(&shared, || {
            self.fetch_build_requires_probe(&normalized, ver)
        })
        .await
    }

    async fn fetch_build_requires_probe(
        &self,
        pkg: &str,
        ver: &Version,
    ) -> Result<super::build_requires::BuildRequiresProbe, MetadataError> {
        let ver_str = ver.to_string();
        let Some(url) = self.primary.version_json_url(pkg, &ver_str) else {
            return Err(MetadataError::NoVersionMetadataMirror {
                package: pkg.to_string(),
                version: ver_str,
            });
        };
        let json = self.get_build_requires_json(pkg, &ver_str, &url).await?;
        let _sdist_permit = self
            .sdist_sem
            .acquire()
            .await
            .expect("semaphore not closed");
        super::build_requires::probe_build_requires_from_version_json(
            &self.http,
            &json,
            &self.sdist_cache_dir,
        )
        .await
        .map_err(|detail| MetadataError::SdistBuildRequires {
            package: pkg.to_string(),
            version: ver_str,
            detail,
        })
    }

    async fn get_build_requires_json(
        &self,
        pkg: &str,
        ver: &str,
        url: &str,
    ) -> Result<serde_json::Value, MetadataError> {
        let _permit = self.sem.acquire().await.expect("semaphore not closed");
        match self.http.get_json(url).await {
            Ok(json) => Ok(json),
            // 版本在索引中不存在：视为该候选不可用，让调用方跳过而非中止。
            Err(HttpError::Http { status: 404, .. }) => {
                Err(MetadataError::VersionNotFound {
                    package: pkg.to_string(),
                    version: ver.to_string(),
                })
            }
            Err(e) => Err(map_http_err(e, pkg, Some(ver))),
        }
    }
}
