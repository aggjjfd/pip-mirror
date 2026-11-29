use std::path::{Path, PathBuf};

use serde::Deserialize;

pub mod validator;

const DEFAULT_INCLUDE_SOURCE: bool = false;
const DEFAULT_RESOLVE_WORKERS: usize = 8;
const DEFAULT_METADATA_WORKERS: usize = 32;
const DEFAULT_DOWNLOAD_WORKERS: usize = 8;
const DEFAULT_TOP_VERSIONS_PER_PACKAGE: usize = 5;
const DEFAULT_ADJACENT_VERSIONS_PER_SIDE: usize = 2;
const DEFAULT_LINUX_MAX_GLIBC: &str = "2.39";
const DEFAULT_SERVER_PORT: u16 = 8080;
const DEFAULT_SERVER_HOST: &str = "127.0.0.1";

/// 用户配置的一个解析目标。
/// python: Python 版本号，如 "3.10" 或 "3.10.0"
/// os:     操作系统，支持 "linux" / "windows"
/// arch:   架构，支持 "x64" / "x86"
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSpec {
    pub python: String,
    pub os: String,
    pub arch: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum PackageSpec {
    Name(String),
    Url(PackageUrlSpec),
}

#[derive(Debug, Clone, Deserialize)]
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

/// 单个镜像源的配置。
///
/// TOML 里既接受简单的字符串写法（`"https://pypi.org"`），也接受带路径模板的表写法：
///
/// ```toml
/// pypi_urls = [
///     "https://pypi.org",
///     { url = "https://mirrors.ustc.edu.cn/pypi", json_path = "/json/{}" },
///     { url = "https://mirrors.aliyun.com/pypi", json_path = "/web/json/{}" },
/// ]
/// ```
///
/// `json_path` 里的 `{}` 会被替换为包名；省略时使用 PyPI 官方格式 `/pypi/{}/json`。
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum MirrorSpec {
    Url(String),
    Detailed(MirrorDetail),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorDetail {
    pub url: String,
    /// 包索引 JSON 路径模板，`{}` 替换为包名。
    #[serde(default)]
    pub json_path: Option<String>,
}

impl MirrorSpec {
    pub fn url(&self) -> &str {
        match self {
            MirrorSpec::Url(u) => u,
            MirrorSpec::Detailed(d) => &d.url,
        }
    }

    /// 路径模板（若配置了）。
    pub fn json_path(&self) -> Option<&str> {
        match self {
            MirrorSpec::Url(_) => None,
            MirrorSpec::Detailed(d) => d.json_path.as_deref(),
        }
    }

    /// 包索引 URL。模板缺失时按 PyPI 官方格式拼接。
    pub fn package_index_url(&self, package: &str) -> String {
        self.render(&[package], "pypi/{}/json")
    }

    /// 版本元数据 URL。模板缺失时按 PyPI 官方格式拼接。
    pub fn version_json_url(&self, package: &str, version: &str) -> String {
        self.render(&[package, version], "pypi/{}/{}/json")
    }

    /// 按顺序把 `args` 填入模板里的每个 `{}`。
    ///
    /// 自定义模板（如 `/json/{}`）通常只有包名占位；多余的参数会被忽略，
    /// 未被填充的 `{}` 保持原样，便于尽早暴露配置错误。
    fn render(&self, args: &[&str], default_suffix: &str) -> String {
        let base = self.url().trim_end_matches('/');
        let filled = fill_template(self.template(default_suffix), args);

        // 模板统一以 `/` 开头，避免与 base 拼接出双斜杠。
        if filled.starts_with('/') {
            format!("{base}{filled}")
        } else {
            format!("{base}/{filled}")
        }
    }

    /// 取自定义模板，缺省时用官方格式。
    fn template<'a>(&'a self, default_suffix: &'a str) -> &'a str {
        match self {
            MirrorSpec::Detailed(d) => d.json_path.as_deref(),
            MirrorSpec::Url(_) => None,
        }
        .unwrap_or(default_suffix)
    }
}

/// 归一化后去重追加镜像；空 URL 直接忽略。
fn push_unique(
    specs: &mut Vec<MirrorSpec>,
    seen: &mut Vec<String>,
    spec: MirrorSpec,
) {
    let url = spec.url().trim_end_matches('/').to_string();
    if url.is_empty() || seen.contains(&url) {
        return;
    }
    seen.push(url);
    specs.push(spec);
}

/// 按顺序把 `args` 填入模板里的每个 `{}`；多余参数忽略，未填的占位符保持原样。
fn fill_template(template: &str, args: &[&str]) -> String {
    let mut filled = String::with_capacity(template.len() + 32);
    let mut rest = template;
    for arg in args {
        let Some((head, tail)) = rest.split_once("{}") else {
            break;
        };
        filled.push_str(head);
        filled.push_str(arg);
        rest = tail;
    }
    filled.push_str(rest);
    filled
}

impl From<String> for MirrorSpec {
    fn from(value: String) -> Self {
        MirrorSpec::Url(value)
    }
}

impl From<&str> for MirrorSpec {
    fn from(value: &str) -> Self {
        MirrorSpec::Url(value.to_string())
    }
}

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
    #[serde(default = "default_download_workers")]
    pub download_workers: usize,
    #[serde(default = "default_top_versions_per_package")]
    pub top_versions_per_package: usize,
    #[serde(default = "default_adjacent_versions_per_side")]
    pub adjacent_versions_per_side: usize,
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
fn default_pypi_url() -> String {
    "https://pypi.org".into()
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
fn default_download_workers() -> usize {
    DEFAULT_DOWNLOAD_WORKERS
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
    /// 生效的镜像池（去重，保证非空）。
    pub fn effective_mirror_specs(&self) -> Vec<MirrorSpec> {
        let mut specs: Vec<MirrorSpec> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        if !self.pypi_url.is_empty() {
            push_unique(
                &mut specs,
                &mut seen,
                MirrorSpec::Url(self.pypi_url.clone()),
            );
        }
        for spec in &self.pypi_urls {
            push_unique(&mut specs, &mut seen, spec.clone());
        }
        if specs.is_empty() {
            specs.push(MirrorSpec::Url(default_pypi_url()));
        }
        specs
    }

    /// 生效的镜像 URL 列表（丢弃路径模板，仅用于展示与校验）。
    pub fn effective_mirrors(&self) -> Vec<String> {
        self.effective_mirror_specs()
            .iter()
            .map(|s| s.url().to_string())
            .collect()
    }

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
            pypi_url: default_pypi_url(),
            pypi_urls: vec![],
            index_url: default_index_url(),
            include_source: default_include_source(),
            resolve_workers: default_resolve_workers(),
            metadata_workers: default_metadata_workers(),
            download_workers: default_download_workers(),
            top_versions_per_package: default_top_versions_per_package(),
            adjacent_versions_per_side: default_adjacent_versions_per_side(),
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
}
