use std::path::PathBuf;

use pip_mirror::config::{Config, PackageSpec, PackageUrlSpec, UvEmbedConfig};
use pip_mirror::http::HttpClient;
use pip_mirror::sync::SyncPipeline;

fn test_config(repo: PathBuf) -> Config {
    Config {
        packages: vec![],
        repository_dir: repo,
        incremental_dir: PathBuf::from("./incremental"),
        pypi_url: "https://pypi.org".to_string(),
        pypi_urls: vec![],
        index_url: "https://mirrors.ustc.edu.cn/pypi/simple".to_string(),
        include_source: false,
        resolve_workers: 1,
        metadata_workers: 1,
        sdist_workers: 1,
        download_workers: 1,
        runtime_threads: None,
        http_timeout_secs: 300,
        hash_workers: 1,
        download_python_builds: false,
        top_versions_per_package: 1,
        adjacent_versions_per_side: 0,
        exclude_packages: vec![],
        allow_prerelease: false,
        linux_max_glibc: "2.39".to_string(),
        server_port: 8080,
        server_host: "127.0.0.1".to_string(),
        targets: vec![],
        uv_embed: UvEmbedConfig::default(),
    }
}

#[tokio::test]
async fn test_pipeline_dry_run_empty_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let config = test_config(tmp.path().to_path_buf());
    let client = HttpClient::builder().build().unwrap();
    let pkgs: Vec<PackageSpec> = vec![];

    let outcome = SyncPipeline::new(&config, client, &pkgs)
        .no_deps(false)
        .dry_run(true)
        .download_python_builds(false)
        .run(None)
        .await
        .expect("dry run should succeed");

    assert!(outcome.downloaded.is_empty());
    assert!(outcome.skipped.is_empty());
    assert!(outcome.failed.is_empty());
}

#[tokio::test]
async fn test_pipeline_dry_run_url_wheel_no_deps() {
    let tmp = tempfile::tempdir().unwrap();
    let config = test_config(tmp.path().to_path_buf());
    let pkgs = vec![PackageSpec::Url(PackageUrlSpec {
        url: "https://example.com/mypkg-1.0-py3-none-any.whl".to_string(),
        sha256: None,
    })];

    let client = HttpClient::builder().build().unwrap();
    let outcome = SyncPipeline::new(&config, client, &pkgs)
        .no_deps(true)
        .dry_run(true)
        .download_python_builds(false)
        .run(None)
        .await
        .expect("dry run should succeed");

    assert!(outcome.downloaded.is_empty());
    assert!(outcome.skipped.is_empty());
    assert!(outcome.failed.is_empty());
}

#[tokio::test]
async fn test_default_pipeline_writes_lock_and_reuses_it() {
    let tmp = tempfile::tempdir().unwrap();
    let config = test_config(tmp.path().join("repo"));
    let lock_path = tmp.path().join("pip-mirror.lock");
    let pkgs: Vec<PackageSpec> = vec![];

    SyncPipeline::new(&config, HttpClient::builder().build().unwrap(), &pkgs)
        .lock_path(lock_path.clone())
        .download_python_builds(false)
        .run(None)
        .await
        .expect("default sync should succeed");
    assert!(lock_path.is_file(), "default sync must write a lock file");

    let outcome = SyncPipeline::new(
        &config,
        HttpClient::builder().build().unwrap(),
        &pkgs,
    )
    .from_lock(Some(lock_path))
    .dry_run(true)
    .download_python_builds(false)
    .run(None)
    .await
    .expect("from-lock should reuse the plan without network access");
    assert!(outcome.downloaded.is_empty());
}

#[tokio::test]
async fn test_resolve_only_writes_lock_without_creating_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let config = test_config(repo.clone());
    let lock_path = tmp.path().join("pip-mirror.lock");
    let pkgs: Vec<PackageSpec> = vec![];

    SyncPipeline::new(&config, HttpClient::builder().build().unwrap(), &pkgs)
        .lock_path(lock_path.clone())
        .resolve_only(true)
        .download_python_builds(false)
        .run(None)
        .await
        .expect("resolve-only should succeed");

    assert!(lock_path.is_file());
    assert!(
        !repo.exists(),
        "resolve-only must not initialize the repository"
    );
}
