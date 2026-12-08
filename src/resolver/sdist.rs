use std::io::Read;
use std::path::{Path, PathBuf};

use futures::{Stream, StreamExt};
use tokio::io::AsyncWriteExt;

use crate::http::{HttpClient, HttpError};

const PYPROJECT_FILE_NAME: &str = "pyproject.toml";

pub fn cache_file_path(
    cache_dir: &Path,
    filename: &str,
) -> Result<PathBuf, String> {
    let path = Path::new(filename);
    let valid = path.components().count() == 1
        && matches!(
            path.components().next(),
            Some(std::path::Component::Normal(_))
        );
    if !valid {
        return Err(format!("源码包文件名无效: {filename}"));
    }
    Ok(cache_dir.join(path))
}

pub async fn download_sdist_to(
    client: &HttpClient,
    url: &str,
    dest: &Path,
) -> Result<(), String> {
    if dest.is_file() {
        tracing::debug!("复用 sdist 缓存: {}", dest.display());
        return Ok(());
    }
    let tmp = crate::downloader::temporary_path(dest);
    if let Err(err) = fetch_sdist(client, url, dest, &tmp).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    tokio::fs::rename(&tmp, dest)
        .await
        .map_err(|e| format!("保存源码包失败: {e}"))
}

async fn fetch_sdist(
    client: &HttpClient,
    url: &str,
    dest: &Path,
    tmp: &Path,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("创建 sdist 缓存目录失败: {e}"))?;
    }
    let (_, stream) = client
        .get_stream(url)
        .await
        .map_err(|e| format!("下载源码包失败: {e}"))?;
    write_sdist_stream(stream, tmp)
        .await
        .map_err(|e| format!("下载源码包失败: {e}"))
}

async fn write_sdist_stream<S>(mut stream: S, dest: &Path) -> Result<(), String>
where
    S: Stream<Item = Result<bytes::Bytes, HttpError>> + Unpin,
{
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("创建缓存文件失败: {e}"))?;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入缓存文件失败: {e}"))?;
    }
    file.flush()
        .await
        .map_err(|e| format!("刷新缓存文件失败: {e}"))
}

pub fn extract_pyproject_from_sdist(
    path: &Path,
    filename: &str,
) -> Result<Option<String>, String> {
    if filename.ends_with(".zip") {
        return extract_pyproject_from_zip(path);
    }
    if filename.ends_with(".tar.gz")
        || filename.ends_with(".tgz")
        || filename.ends_with(".tar")
    {
        return extract_pyproject_from_tar(path, filename);
    }
    Err(format!("不支持的源码包格式: {filename}"))
}

fn extract_pyproject_from_zip(path: &Path) -> Result<Option<String>, String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("打开源码包失败: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("zip 解包失败: {e}"))?;
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|e| format!("zip 读取条目失败: {e}"))?;
        if !is_pyproject_entry(file.name()) {
            continue;
        }
        let mut content = String::new();
        file.read_to_string(&mut content)
            .map_err(|e| format!("读取 pyproject.toml 失败: {e}"))?;
        return Ok(Some(content));
    }
    Ok(None)
}

fn extract_pyproject_from_tar(
    path: &Path,
    filename: &str,
) -> Result<Option<String>, String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("打开源码包失败: {e}"))?;
    if filename.ends_with(".tar") {
        return extract_pyproject_from_tar_archive(tar::Archive::new(file));
    }
    let decoder = flate2::read::GzDecoder::new(file);
    extract_pyproject_from_tar_archive(tar::Archive::new(decoder))
}

fn extract_pyproject_from_tar_archive<R>(
    mut archive: tar::Archive<R>,
) -> Result<Option<String>, String>
where
    R: Read,
{
    let entries = archive
        .entries()
        .map_err(|e| format!("tar 读取条目失败: {e}"))?;
    for entry in entries {
        let mut file = entry.map_err(|e| format!("tar 条目读取失败: {e}"))?;
        let path = file.path().map_err(|e| format!("tar 路径读取失败: {e}"))?;
        if !is_pyproject_entry(
            path.as_ref().as_os_str().to_string_lossy().as_ref(),
        ) {
            continue;
        }
        let mut content = String::new();
        file.read_to_string(&mut content)
            .map_err(|e| format!("读取 pyproject.toml 失败: {e}"))?;
        return Ok(Some(content));
    }
    Ok(None)
}

fn is_pyproject_entry(path: &str) -> bool {
    path.rsplit(['/', '\\']).next() == Some(PYPROJECT_FILE_NAME)
}
