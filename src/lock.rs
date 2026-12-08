use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::path::{Component, Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uv_pep440::Version;

use crate::config::{Config, PackageSpec, TargetSpec};
use crate::downloader::{Downloadable, DownloadableItem, PrefetchedFile};
use crate::resolver::plan::DependencyPlan;

pub const DEFAULT_LOCK_FILENAME: &str = "pip-mirror.lock";
pub const SDIST_CACHE_DIR: &str = ".sdist-cache";
const LOCK_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockFile {
    pub version: u32,
    pub generated_at: String,
    pub config_fingerprint: String,
    pub targets: Vec<TargetSpec>,
    pub top_packages: Vec<PackageSpec>,
    pub files: Vec<DownloadableItem>,
    #[serde(default)]
    pub prefetched_sdists: Vec<LockedSdist>,
    pub solved_versions: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedSdist {
    pub package: String,
    pub filename: String,
    pub path: String,
}

/// 决定"解是否成立"的字段。
///
/// 不含 `exclude_packages` 与顶层包列表：两者都在加载时按当前配置过滤，
/// 不必重新解析。新增顶层包时必须重新解析，否则新包不会出现在计划中。
#[derive(Serialize)]
struct HardFingerprint<'a> {
    targets: &'a [TargetSpec],
    linux_max_glibc: &'a str,
    allow_prerelease: bool,
    include_source: bool,
    no_deps: bool,
}

pub fn default_path(config_path: Option<&Path>) -> PathBuf {
    let config_path = config_path.unwrap_or(Path::new("pip-mirror.toml"));
    config_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(DEFAULT_LOCK_FILENAME)
}

pub fn cache_dir(lock_path: &Path) -> PathBuf {
    lock_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(SDIST_CACHE_DIR)
}

fn fingerprint(
    config: &Config,
    no_deps: bool,
) -> Result<String, serde_json::Error> {
    let input = HardFingerprint {
        targets: &config.targets,
        linux_max_glibc: &config.linux_max_glibc,
        allow_prerelease: config.allow_prerelease,
        include_source: config.include_source,
        no_deps,
    };
    let bytes = serde_json::to_vec(&input)?;
    Ok(format!(
        "sha256:{}",
        crate::hex_digest(&Sha256::digest(&bytes))
    ))
}

impl LockFile {
    fn from_plan(
        lock_path: &Path,
        config: &Config,
        packages: &[PackageSpec],
        no_deps: bool,
        plan: &DependencyPlan,
    ) -> Result<Self, Box<dyn Error>> {
        let mut solved_versions = BTreeMap::new();
        for entry in &plan.solved_versions {
            let mut versions: Vec<_> =
                entry.value().iter().map(ToString::to_string).collect();
            versions.sort();
            versions.dedup();
            solved_versions.insert(entry.key().clone(), versions);
        }
        Ok(Self {
            version: LOCK_VERSION,
            generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            config_fingerprint: fingerprint(config, no_deps)?,
            targets: config.targets.clone(),
            top_packages: packages.to_vec(),
            files: plan.planned_files.clone(),
            prefetched_sdists: locked_sdists(lock_path, plan)?,
            solved_versions,
        })
    }

    pub fn save(
        lock_path: &Path,
        config: &Config,
        packages: &[PackageSpec],
        no_deps: bool,
        plan: &DependencyPlan,
    ) -> Result<(), Box<dyn Error>> {
        let lock = Self::from_plan(lock_path, config, packages, no_deps, plan)?;
        lock.write(lock_path)
    }

    fn write(&self, lock_path: &Path) -> Result<(), Box<dyn Error>> {
        if let Some(parent) = lock_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self)?;
        let tmp = crate::downloader::temporary_path(lock_path);
        if let Err(err) = std::fs::write(&tmp, bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        if let Err(err) = std::fs::rename(&tmp, lock_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    pub fn load(
        lock_path: &Path,
        config: &Config,
        packages: &[PackageSpec],
        no_deps: bool,
    ) -> Result<DependencyPlan, Box<dyn Error>> {
        let bytes = std::fs::read(lock_path).map_err(|err| {
            format!("读取 lock 文件 {} 失败: {err}", lock_path.display())
        })?;
        let lock: Self = serde_json::from_slice(&bytes).map_err(|err| {
            format!("解析 lock 文件 {} 失败: {err}", lock_path.display())
        })?;
        lock.validate(config, packages, no_deps)?;
        lock.into_plan(lock_path, config)
    }

    fn validate(
        &self,
        config: &Config,
        _packages: &[PackageSpec],
        no_deps: bool,
    ) -> Result<(), Box<dyn Error>> {
        if self.version != LOCK_VERSION {
            return Err(format!(
                "不支持的 lock 版本 {}，当前仅支持 {LOCK_VERSION}",
                self.version
            )
            .into());
        }
        let expected = fingerprint(config, no_deps)?;
        if self.config_fingerprint != expected {
            return Err(
                "lock 与当前配置不兼容（targets、glibc 上限、预发布策略或 include_source 已变化），请重新运行 --resolve-only"
                    .into(),
            );
        }
        Ok(())
    }

    fn into_plan(
        self,
        lock_path: &Path,
        config: &Config,
    ) -> Result<DependencyPlan, Box<dyn Error>> {
        let solved_versions = DashMap::new();
        for (package, versions) in self.solved_versions {
            let parsed = versions
                .iter()
                .map(|version| parse_lock_version(&package, version))
                .collect::<Result<Vec<_>, _>>()?;
            solved_versions.insert(package, parsed);
        }
        let files = apply_excludes(self.files, &config.exclude_packages);
        Ok(DependencyPlan {
            planned_files: files,
            prefetched_files: load_prefetched_sdists(
                lock_path,
                self.prefetched_sdists,
            )?,
            solved_versions,
        })
    }
}

/// 按当前 `exclude_packages` 过滤 lock 中的文件。
///
/// 顶层 `packages` 显式声明的包不受排除规则影响，与解析阶段一致。
fn apply_excludes(
    files: Vec<DownloadableItem>,
    patterns: &[String],
) -> Vec<DownloadableItem> {
    let exclude = crate::resolver::markers::ExcludePatterns::new(patterns);
    if exclude.is_empty() {
        return files;
    }
    files
        .into_iter()
        .filter(|item| !exclude.matches(item.package_name()))
        .collect()
}

fn parse_lock_version(package: &str, version: &str) -> Result<Version, String> {
    version.parse::<Version>().map_err(|err| {
        format!("lock 中 {package} 的版本 {version} 无效: {err}")
    })
}

fn locked_sdists(
    lock_path: &Path,
    plan: &DependencyPlan,
) -> Result<Vec<LockedSdist>, Box<dyn Error>> {
    let base = lock_path.parent().unwrap_or(Path::new("."));
    let mut entries = Vec::new();
    for ((package, filename), prefetched) in &plan.prefetched_files {
        let PrefetchedFile::Path(path) = prefetched else {
            continue;
        };
        let relative = path.strip_prefix(base).map_err(|_| {
            format!("sdist 缓存 {} 不在 lock 目录内", path.display())
        })?;
        validate_cache_relative_path(relative)?;
        entries.push(LockedSdist {
            package: package.clone(),
            filename: filename.clone(),
            path: relative.to_string_lossy().replace('\\', "/"),
        });
    }
    entries.sort_by(|left, right| {
        (&left.package, &left.filename).cmp(&(&right.package, &right.filename))
    });
    Ok(entries)
}

fn load_prefetched_sdists(
    lock_path: &Path,
    entries: Vec<LockedSdist>,
) -> Result<HashMap<(String, String), PrefetchedFile>, Box<dyn Error>> {
    let base = lock_path.parent().unwrap_or(Path::new("."));
    let mut prefetched = HashMap::new();
    for entry in entries {
        let relative = PathBuf::from(&entry.path);
        validate_cache_relative_path(&relative)?;
        let path = base.join(relative);
        if !path.is_file() {
            tracing::warn!(
                "lock 中的 sdist 缓存不存在，将重新下载: {}",
                path.display()
            );
            continue;
        }
        prefetched.insert(
            (entry.package, entry.filename),
            PrefetchedFile::Path(path),
        );
    }
    Ok(prefetched)
}

fn validate_cache_relative_path(path: &Path) -> Result<(), Box<dyn Error>> {
    let mut components = path.components();
    let in_cache = matches!(
        components.next(),
        Some(Component::Normal(name)) if name == SDIST_CACHE_DIR
    );
    let safe = !path.is_absolute()
        && components
            .all(|component| matches!(component, Component::Normal(_)));
    if !in_cache || !safe {
        return Err(
            format!("lock 中 sdist 缓存路径无效: {}", path.display()).into()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::{Downloadable, ExplicitWheel, RemoteFile};

    fn test_plan(cache: &Path) -> DependencyPlan {
        let file = RemoteFile::builder()
            .filename("demo-1.0.tar.gz")
            .url("https://example.com/demo-1.0.tar.gz")
            .package_name("demo")
            .version("1.0")
            .sha256(Some("abc".into()))
            .size(Some(3))
            .build();
        let solved_versions = DashMap::new();
        solved_versions.insert("demo".into(), vec!["1.0".parse().unwrap()]);
        let explicit = ExplicitWheel {
            filename: "other-2.0-py3-none-any.whl".into(),
            url: "https://example.com/other-2.0-py3-none-any.whl".into(),
            sha256: None,
            package_name: "other".into(),
            version: "2.0".into(),
        };
        DependencyPlan {
            planned_files: vec![
                DownloadableItem::Remote(file),
                DownloadableItem::Explicit(explicit),
            ],
            prefetched_files: HashMap::from([(
                ("demo".into(), "demo-1.0.tar.gz".into()),
                PrefetchedFile::Path(cache.join("demo-1.0.tar.gz")),
            )]),
            solved_versions,
        }
    }

    #[test]
    fn lock_round_trip_preserves_files_and_sdist_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join(SDIST_CACHE_DIR);
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("demo-1.0.tar.gz"), b"abc").unwrap();
        let config = Config::default();
        let packages = vec![PackageSpec::Name("demo".into())];
        let path = tmp.path().join(DEFAULT_LOCK_FILENAME);
        LockFile::save(&path, &config, &packages, false, &test_plan(&cache))
            .unwrap();

        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains("\"source\": \"remote\""));
        assert!(json.contains(".sdist-cache/demo-1.0.tar.gz"));
        let plan = LockFile::load(&path, &config, &packages, false).unwrap();
        assert_eq!(plan.planned_files[0].filename(), "demo-1.0.tar.gz");
        assert!(plan.planned_files[1].is_explicit_url());
        assert!(
            plan.prefetched_files
                .contains_key(&("demo".into(), "demo-1.0.tar.gz".into()))
        );
    }

    #[test]
    fn lock_rejects_changed_resolution_config() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join(SDIST_CACHE_DIR);
        std::fs::create_dir(&cache).unwrap();
        let config = Config::default();
        let packages = vec![PackageSpec::Name("demo".into())];
        let path = tmp.path().join(DEFAULT_LOCK_FILENAME);
        LockFile::save(&path, &config, &packages, false, &test_plan(&cache))
            .unwrap();
        let mut changed = config;
        changed.targets.clear();
        let err = LockFile::load(&path, &changed, &packages, false)
            .expect_err("changed targets must fail");
        assert!(err.to_string().contains("lock 与当前配置不兼容"));
    }

    #[test]
    fn lock_reuses_plan_when_only_excludes_change() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join(SDIST_CACHE_DIR);
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("demo-1.0.tar.gz"), b"abc").unwrap();
        let config = Config::default();
        let packages = vec![PackageSpec::Name("demo".into())];
        let path = tmp.path().join(DEFAULT_LOCK_FILENAME);
        LockFile::save(&path, &config, &packages, false, &test_plan(&cache))
            .unwrap();

        let mut changed = config;
        changed.exclude_packages.push("demo".into());
        let plan = LockFile::load(&path, &changed, &packages, false)
            .expect("exclude-only change must reuse the lock");
        assert!(
            plan.planned_files
                .iter()
                .all(|item| item.package_name() != "demo"),
            "excluded package must be filtered out"
        );
        assert_eq!(plan.planned_files.len(), 1);
    }

    #[test]
    fn relative_lock_path_keeps_sdist_cache_relative() {
        let plan = test_plan(Path::new(SDIST_CACHE_DIR));
        let entries = locked_sdists(Path::new(DEFAULT_LOCK_FILENAME), &plan)
            .expect("relative paths should work");
        assert_eq!(entries[0].path, ".sdist-cache/demo-1.0.tar.gz");
    }

    #[test]
    fn cache_path_rejects_parent_traversal() {
        assert!(validate_cache_relative_path(Path::new("../secret")).is_err());
        assert!(
            validate_cache_relative_path(Path::new(".sdist-cache/../secret"))
                .is_err()
        );
    }
}
