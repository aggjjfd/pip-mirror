//! 镜像源配置：URL 模板、镜像池挑选与去重。

use serde::Deserialize;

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
    /// 版本级 JSON 路径模板，第一个 `{}` 替换为包名、第二个替换为版本号。
    ///
    /// 未配置时该镜像不参与版本级请求——多数镜像站的 `json_path` 只有包名一个
    /// 占位符，拿来拼版本级 URL 会静默丢掉版本号，拼出必然 404 的路径。
    #[serde(default)]
    pub version_json_path: Option<String>,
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

    /// 是否提供版本级元数据接口（`/pypi/{name}/{version}/json`）。
    pub fn supports_version_metadata(&self) -> bool {
        match self {
            MirrorSpec::Url(_) => true,
            MirrorSpec::Detailed(d) => d.version_json_path.is_some(),
        }
    }

    /// 包索引 URL。模板缺失时按 PyPI 官方格式拼接。
    pub fn package_index_url(&self, package: &str) -> String {
        self.render(&[package], "pypi/{}/json")
    }

    /// 版本元数据 URL；该镜像不支持版本级接口时返回 `None`。
    ///
    /// 简单字符串写法隐含 PyPI 官方格式，两个占位符都能填上，因此总是支持。
    /// 表写法必须显式给出 `version_json_path`，否则视为不支持——用包级模板
    /// 拼版本级路径会丢掉版本号，得到必然 404 的 URL。
    pub fn version_json_url(
        &self,
        package: &str,
        version: &str,
    ) -> Option<String> {
        let template = match self {
            MirrorSpec::Url(_) => "pypi/{}/{}/json",
            MirrorSpec::Detailed(d) => d.version_json_path.as_deref()?,
        };
        Some(self.render_with(template, &[package, version]))
    }

    /// 按顺序把 `args` 填入模板里的每个 `{}`。
    fn render(&self, args: &[&str], default_suffix: &str) -> String {
        self.render_with(self.template(default_suffix), args)
    }

    fn render_with(&self, template: &str, args: &[&str]) -> String {
        let base = self.url().trim_end_matches('/');
        let filled = fill_template(template, args);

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

/// 从镜像池里挑出版本级元数据的来源镜像。
///
/// 优先选声明了 `version_json_path` 的那个；整池都不支持时退回第一个，
/// 由请求处报 `NoVersionMetadataMirror`。空池按官方源处理。
pub fn pick_version_metadata_mirror(specs: &[MirrorSpec]) -> MirrorSpec {
    specs
        .iter()
        .find(|s| s.supports_version_metadata())
        .or_else(|| specs.first())
        .cloned()
        .unwrap_or_else(|| MirrorSpec::Url(default_pypi_url()))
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

fn default_pypi_url() -> String {
    "https://pypi.org".into()
}

impl super::Config {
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

    /// 版本级元数据的来源镜像：优先选声明了 `version_json_path` 的那个。
    ///
    /// 版本级接口（`/pypi/{name}/{version}/json`）并非所有镜像都提供，不能简单
    /// 按顺序取第一个，否则镜像池头部是无该接口的站时，每次版本级请求都会 404。
    /// 整池都不支持时退回第一个，由请求处报 `NoVersionMetadataMirror`。
    pub fn version_metadata_mirror(&self) -> MirrorSpec {
        pick_version_metadata_mirror(&self.effective_mirror_specs())
    }
}
