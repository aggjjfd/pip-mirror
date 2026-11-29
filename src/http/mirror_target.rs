use reqwest::Url;

/// 单个镜像在中间件里的表示：origin 用于识别请求，`json_path` 决定改写后的路径形态。
#[derive(Debug, Clone)]
pub struct MirrorTarget {
    pub origin: Url,
    /// 路径模板，`{}` 由请求中的包名填充；None 表示沿用原路径。
    pub json_path: Option<String>,
}

impl MirrorTarget {
    pub fn new(origin: Url) -> Self {
        Self {
            origin,
            json_path: None,
        }
    }

    /// 是否提供版本级元数据接口（`/pypi/{name}/{version}/json`）。
    /// 目前只有 PyPI 官方有；配了 `json_path` 的镜像只有包级索引。
    pub fn supports_version_metadata(&self) -> bool {
        self.json_path.is_none()
    }

    /// 按本镜像模板重建包级索引路径；模板缺失时保持原路径。
    pub fn rewrite_package_path(&self, original_path: &str) -> Option<String> {
        let template = self.json_path.as_ref()?;
        let package = extract_package(original_path)?;
        Some(template.replace("{}", package))
    }
}

/// 去掉 `/pypi/` 前缀与 `/json` 后缀后的中间段。
fn pypi_middle(path: &str) -> Option<&str> {
    path.strip_prefix("/pypi/")?.strip_suffix("/json")
}

/// 是否为版本级元数据请求：`/pypi/{name}/{version}/json`。
pub fn is_version_request(path: &str) -> bool {
    pypi_middle(path).is_some_and(|rest| rest.split('/').count() == 2)
}

/// 从包级路径 `/pypi/{name}/json` 中取出包名。
fn extract_package(path: &str) -> Option<&str> {
    pypi_middle(path).filter(|rest| !rest.is_empty() && !rest.contains('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_package_only_accepts_package_level_paths() {
        assert_eq!(extract_package("/pypi/numpy/json"), Some("numpy"));
        assert_eq!(extract_package("/pypi/numpy/2.5.5/json"), None);
        assert_eq!(extract_package("/other/numpy/json"), None);
    }

    #[test]
    fn test_is_version_request() {
        assert!(is_version_request("/pypi/numpy/2.5.5/json"));
        assert!(!is_version_request("/pypi/numpy/json"));
        assert!(!is_version_request("/other/x/1.0/json"));
    }

    #[test]
    fn test_rewrite_package_path_with_template() {
        let target = MirrorTarget {
            origin: Url::parse("https://mirrors.ustc.edu.cn/pypi").unwrap(),
            json_path: Some("/json/{}".to_string()),
        };
        assert_eq!(
            target.rewrite_package_path("/pypi/numpy/json").as_deref(),
            Some("/json/numpy")
        );
        assert_eq!(target.rewrite_package_path("/pypi/numpy/2.5.5/json"), None);
    }

    #[test]
    fn test_version_support() {
        let official =
            MirrorTarget::new(Url::parse("https://pypi.org").unwrap());
        assert!(official.supports_version_metadata());

        let mirror = MirrorTarget {
            origin: Url::parse("https://mirrors.ustc.edu.cn/pypi").unwrap(),
            json_path: Some("/json/{}".to_string()),
        };
        assert!(!mirror.supports_version_metadata());
    }
}
