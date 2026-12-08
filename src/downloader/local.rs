use std::path::Path;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use crate::downloader::Downloadable;
use crate::hex_digest;

pub async fn copy_local_wheel(
    url: &str,
    item: &dyn Downloadable,
    dest: &Path,
) -> (bool, String) {
    let parsed = match Url::parse(url) {
        Ok(parsed) => parsed,
        Err(e) => return (false, format!("无效的 file URL: {e}")),
    };
    let source = match parsed.to_file_path() {
        Ok(path) => path,
        Err(_) => return (false, "无法将 file URL 转换为文件路径".into()),
    };
    copy_local_file(&source, item.sha256(), dest).await
}

pub async fn copy_local_file(
    source: &Path,
    expected_sha256: Option<&str>,
    dest: &Path,
) -> (bool, String) {
    let tmp = super::temporary_path(dest);
    match copy_stream(source, &tmp, dest, expected_sha256).await {
        Ok(()) => (true, String::new()),
        Err(err) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            (false, err)
        }
    }
}

async fn copy_stream(
    source: &Path,
    tmp: &Path,
    dest: &Path,
    expected_sha256: Option<&str>,
) -> Result<(), String> {
    let mut input = open_input(source).await?;
    let mut output = create_output(tmp, dest).await?;
    let hasher = copy_contents(&mut input, &mut output).await?;
    verify_sha256(hasher, expected_sha256)?;
    tokio::fs::rename(tmp, dest)
        .await
        .map_err(|e| format!("重命名: {e}"))
}

async fn open_input(source: &Path) -> Result<tokio::fs::File, String> {
    tokio::fs::File::open(source)
        .await
        .map_err(|e| format!("读取本地文件失败 {}: {e}", source.display()))
}

async fn create_output(
    tmp: &Path,
    dest: &Path,
) -> Result<tokio::fs::File, String> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("创建目录失败: {e}"))?;
    }
    tokio::fs::File::create(tmp)
        .await
        .map_err(|e| format!("创建临时文件失败: {e}"))
}

async fn copy_contents(
    input: &mut tokio::fs::File,
    output: &mut tokio::fs::File,
) -> Result<Sha256, String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let count = input
            .read(&mut buffer)
            .await
            .map_err(|e| format!("读取本地文件失败: {e}"))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .await
            .map_err(|e| format!("写入临时文件失败: {e}"))?;
    }
    output
        .flush()
        .await
        .map_err(|e| format!("刷新临时文件失败: {e}"))?;
    Ok(hasher)
}

fn verify_sha256(hasher: Sha256, expected: Option<&str>) -> Result<(), String> {
    if expected.is_some_and(|expected| {
        !hex_digest(&hasher.finalize()).eq_ignore_ascii_case(expected)
    }) {
        return Err("hash 校验失败".into());
    }
    Ok(())
}
