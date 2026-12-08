use std::path::Path;

use tracing::info;

use crate::config::Config;

/// 为已下载的仓库重建索引并打包。
pub async fn cmd_pack(
    config_path: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load(config_path)?;
    let repo = &config.repository_dir;
    if !repo.join("simple").is_dir() {
        return Err(format!(
            "仓库中没有 simple 目录，请先完成下载: {}",
            repo.display()
        )
        .into());
    }
    info!("打包仓库: {}", repo.display());
    crate::sync::finalize_mirror(repo).await?;
    Ok(())
}
