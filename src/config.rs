use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod validator;

const DEFAULT_INCLUDE_SOURCE: bool = false;
const DEFAULT_RESOLVE_WORKERS: usize = 8;
const DEFAULT_METADATA_WORKERS: usize = 32;
const DEFAULT_SDIST_WORKERS: usize = 2;
const DEFAULT_DOWNLOAD_WORKERS: usize = 8;
const DEFAULT_HTTP_TIMEOUT_SECS: u64 = 300;
const DEFAULT_HASH_WORKERS: usize = 8;
const DEFAULT_DOWNLOAD_PYTHON_BUILDS: bool = true;
const DEFAULT_TOP_VERSIONS_PER_PACKAGE: usize = 5;
const DEFAULT_ADJACENT_VERSIONS_PER_SIDE: usize = 2;
const DEFAULT_LINUX_MAX_GLIBC: &str = "2.39";
const DEFAULT_SERVER_PORT: u16 = 8080;
const DEFAULT_SERVER_HOST: &str = "127.0.0.1";

/// 用户配置的一个解析目标。
/// python: Python 版本号，如 "3.10" 或 "3.10.0"
/// os:     操作系统，支持 "linux" / "windows"
/// arch:   架构，支持 "x64" / "x86" / "aarch64"
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSpec {
    pub python: String,
    pub os: String,
    pub arch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PackageSpec {
    Name(String),
    Url(PackageUrlSpec),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageUrlSpec {
    pub url: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

impl PackageSpec {
    pub fn as_url(&self) -> Option<&str> {
        match self {
            PackageSpec::Url(u) => Some(&u.url),
            PackageSpec::Name(_) => None,
        }
    }

    pub fn as_name(&self) -> Option<&str> {
        match self {
            PackageSpec::Name(n) => Some(n),
            PackageSpec::Url(_) => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UvEmbedConfig {
    pub version: Option<String>,
}

pub mod mirror;
pub use mirror::{MirrorDetail, MirrorSpec};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub packages: Vec<PackageSpec>,
    #[serde(default = "default_repository_dir")]
    pub repository_dir: PathBuf,
    #[serde(default = "default_incremental_dir")]
    pub incremental_dir: PathBuf,
    #[serde(default)]
    pub pypi_url: String,
    #[serde(default)]
    pub pypi_urls: Vec<MirrorSpec>,
    #[serde(default = "default_index_url")]
    pub index_url: String,
    #[serde(default = "default_include_source")]
    pub include_source: bool,
    #[serde(default = "default_resolve_workers")]
    pub resolve_workers: usize,
    #[serde(default = "default_metadata_workers")]
    pub metadata_workers: usize,
    #[serde(default = "default_sdist_workers")]
    pub sdist_workers: usize,
    #[serde(default = "default_download_workers")]
    pub download_workers: usize,
    /// 运行时工作线程数。未配置时按 `-t` / `PIP_MIRROR_THREADS` /
    /// `min(CPU, 4)` 的顺序取值。
    #[serde(default)]
    pub runtime_threads: Option<usize>,
    /// 单次 HTTP 请求超时（秒）。
    #[serde(default = "default_http_timeout_secs")]
    pub http_timeout_secs: u64,
    /// 下载完成后计算哈希与写入索引的并发数。
    #[serde(default = "default_hash_workers")]
    pub hash_workers: usize,
    /// 是否同步 Python 解释器镜像。
    #[serde(default = "default_download_python_builds")]
    pub download_python_builds: bool,
    #[serde(default = "default_top_versions_per_package")]
    pub top_versions_per_package: usize,
    #[serde(default = "default_adjacent_versions_per_side")]
    pub adjacent_versions_per_side: usize,
    /// 依赖解析时忽略的包名。支持 shell 风格的 `*` 通配，如 `nvidia-*`。
    ///
    /// 被排除的包不会出现在解里：既不下载，也不展开其依赖。这不影响顶层
    /// `packages` 中显式列出的同名包（显式要求优先）。
    #[serde(default)]
    pub exclude_packages: Vec<String>,
    #[serde(default)]
    pub allow_prerelease: bool,
    #[serde(default = "default_linux_max_glibc")]
    pub linux_max_glibc: String,
    #[serde(default = "default_server_port")]
    pub server_port: u16,
    #[serde(default = "default_server_host")]
    pub server_host: String,
    #[serde(default = "default_targets")]
    pub targets: Vec<TargetSpec>,
    #[serde(default)]
    pub uv_embed: UvEmbedConfig,
}

fn default_repository_dir() -> PathBuf {
    PathBuf::from("./packages")
}
fn default_incremental_dir() -> PathBuf {
    PathBuf::from("./incremental")
}
fn default_index_url() -> String {
    "https://mirrors.ustc.edu.cn/pypi/simple".into()
}
fn default_include_source() -> bool {
    DEFAULT_INCLUDE_SOURCE
}
fn default_resolve_workers() -> usize {
    DEFAULT_RESOLVE_WORKERS
}
fn default_metadata_workers() -> usize {
    DEFAULT_METADATA_WORKERS
}
fn default_sdist_workers() -> usize {
    DEFAULT_SDIST_WORKERS
}
fn default_download_workers() -> usize {
    DEFAULT_DOWNLOAD_WORKERS
}
fn default_http_timeout_secs() -> u64 {
    DEFAULT_HTTP_TIMEOUT_SECS
}
fn default_hash_workers() -> usize {
    DEFAULT_HASH_WORKERS
}
fn default_download_python_builds() -> bool {
    DEFAULT_DOWNLOAD_PYTHON_BUILDS
}
fn default_top_versions_per_package() -> usize {
    DEFAULT_TOP_VERSIONS_PER_PACKAGE
}
fn default_adjacent_versions_per_side() -> usize {
    DEFAULT_ADJACENT_VERSIONS_PER_SIDE
}
fn default_linux_max_glibc() -> String {
    DEFAULT_LINUX_MAX_GLIBC.into()
}
fn default_server_port() -> u16 {
    DEFAULT_SERVER_PORT
}
fn default_server_host() -> String {
    DEFAULT_SERVER_HOST.into()
}

fn default_targets() -> Vec<TargetSpec> {
    vec![
        // Python 3.8
        TargetSpec {
            python: "3.8".into(),
            os: "linux".into(),
            arch: "x64".into(),
        },
        TargetSpec {
            python: "3.8".into(),
            os: "windows".into(),
            arch: "x86".into(),
        },
        TargetSpec {
            python: "3.8".into(),
            os: "windows".into(),
            arch: "x64".into(),
        },
        // Python 3.9
        TargetSpec {
            python: "3.9".into(),
            os: "linux".into(),
            arch: "x64".into(),
        },
        TargetSpec {
            python: "3.9".into(),
            os: "windows".into(),
            arch: "x64".into(),
        },
        // Python 3.10
        TargetSpec {
            python: "3.10".into(),
            os: "linux".into(),
            arch: "x64".into(),
        },
        TargetSpec {
            python: "3.10".into(),
            os: "windows".into(),
            arch: "x64".into(),
        },
        // Python 3.11
        TargetSpec {
            python: "3.11".into(),
            os: "linux".into(),
            arch: "x64".into(),
        },
        TargetSpec {
            python: "3.11".into(),
            os: "windows".into(),
            arch: "x64".into(),
        },
        // Python 3.12
        TargetSpec {
            python: "3.12".into(),
            os: "linux".into(),
            arch: "x64".into(),
        },
        TargetSpec {
            python: "3.12".into(),
            os: "windows".into(),
            arch: "x64".into(),
        },
    ]
}

fn load_explicit(p: &Path) -> Result<Config, Box<dyn std::error::Error>> {
    let content = std::fs::read_to_string(p)?;
    Ok(toml::from_str(&content)?)
}

fn try_env() -> Option<Config> {
    let pkgs = std::env::var("PIP_MIRROR_PACKAGES").ok()?;
    Some(Config {
        packages: pkgs
            .split(',')
            .map(|s| PackageSpec::Name(s.trim().to_string()))
            .collect(),
        ..Config::default()
    })
}

fn try_default_toml() -> Result<Option<Config>, Box<dyn std::error::Error>> {
    let p = Path::new("pip-mirror.toml");
    if !p.exists() {
        return Ok(None);
    }
    Ok(Some(load_explicit(p)?))
}

impl Config {
    pub fn load(
        path: Option<&Path>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let cfg = match path {
            Some(p) if !p.exists() => {
                return Err(format!("配置文件不存在: {}", p.display()).into());
            }
            Some(p) => load_explicit(p)?,
            None => match try_env() {
                Some(cfg) => cfg,
                None => try_default_toml()?.unwrap_or_default(),
            },
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        validator::ConfigValidator::validate(self).map_err(|e| e.to_string())
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            packages: vec![],
            repository_dir: default_repository_dir(),
            incremental_dir: default_incremental_dir(),
            pypi_url: "https://pypi.org".to_string(),
            pypi_urls: vec![],
            index_url: default_index_url(),
            include_source: default_include_source(),
            resolve_workers: default_resolve_workers(),
            metadata_workers: default_metadata_workers(),
            sdist_workers: default_sdist_workers(),
            download_workers: default_download_workers(),
            runtime_threads: None,
            http_timeout_secs: default_http_timeout_secs(),
            hash_workers: default_hash_workers(),
            download_python_builds: default_download_python_builds(),
            top_versions_per_package: default_top_versions_per_package(),
            adjacent_versions_per_side: default_adjacent_versions_per_side(),
            exclude_packages: vec![],
            allow_prerelease: false,
            linux_max_glibc: default_linux_max_glibc(),
            server_port: default_server_port(),
            server_host: default_server_host(),
            targets: default_targets(),
            uv_embed: UvEmbedConfig::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_effective_mirrors_single() {
        let config = Config {
            pypi_url: "https://a.com".into(),
            pypi_urls: vec![],
            ..Config::default()
        };
        assert_eq!(config.effective_mirrors(), vec!["https://a.com"]);
    }

    #[test]
    fn test_effective_mirrors_combined_and_deduped() {
        let config = Config {
            pypi_url: "https://a.com".into(),
            pypi_urls: vec![
                MirrorSpec::Url("https://a.com".into()),
                MirrorSpec::Url("https://b.com".into()),
            ],
            ..Config::default()
        };
        assert_eq!(
            config.effective_mirrors(),
            vec!["https://a.com", "https://b.com"]
        );
    }

    #[test]
    fn test_effective_mirrors_default_when_empty() {
        let config = Config {
            pypi_url: String::new(),
            pypi_urls: vec![],
            ..Config::default()
        };
        assert_eq!(config.effective_mirrors(), vec!["https://pypi.org"]);
    }

    #[test]
    fn test_version_metadata_mirror_skips_package_only_mirrors() {
        let config = Config {
            pypi_url: String::new(),
            pypi_urls: vec![
                MirrorSpec::Detailed(MirrorDetail {
                    url: "https://mirrors.ustc.edu.cn/pypi".into(),
                    json_path: Some("/json/{}".into()),
                    version_json_path: None,
                }),
                MirrorSpec::Url("https://pypi.org".into()),
            ],
            ..Config::default()
        };
        assert_eq!(config.version_metadata_mirror().url(), "https://pypi.org");
    }

    #[test]
    fn test_version_metadata_mirror_falls_back_to_first() {
        let config = Config {
            pypi_url: String::new(),
            pypi_urls: vec![MirrorSpec::Detailed(MirrorDetail {
                url: "https://mirrors.ustc.edu.cn/pypi".into(),
                json_path: Some("/json/{}".into()),
                version_json_path: None,
            })],
            ..Config::default()
        };
        assert_eq!(
            config.version_metadata_mirror().url(),
            "https://mirrors.ustc.edu.cn/pypi"
        );
    }

    #[test]
    fn test_version_json_url_none_without_template() {
        let spec = MirrorSpec::Detailed(MirrorDetail {
            url: "https://mirrors.ustc.edu.cn/pypi".into(),
            json_path: Some("/json/{}".into()),
            version_json_path: None,
        });
        assert_eq!(spec.version_json_url("numpy", "2.5.5"), None);
    }

    #[test]
    fn test_version_json_url_official_format() {
        let spec = MirrorSpec::Url("https://pypi.org".into());
        assert_eq!(
            spec.version_json_url("numpy", "2.5.5").as_deref(),
            Some("https://pypi.org/pypi/numpy/2.5.5/json")
        );
    }

    #[test]
    fn test_version_json_url_explicit_template() {
        let spec = MirrorSpec::Detailed(MirrorDetail {
            url: "https://mirror.example/pypi".into(),
            json_path: Some("/json/{}".into()),
            version_json_path: Some("/json/{}/{}/json".into()),
        });
        assert_eq!(
            spec.version_json_url("numpy", "2.5.5").as_deref(),
            Some("https://mirror.example/pypi/json/numpy/2.5.5/json")
        );
    }
}
