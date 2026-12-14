use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use tracing::info;

#[derive(Parser)]
#[command(name = "pip-mirror", about = "轻量级私有 PIP 仓库")]
struct Cli {
    #[command(subcommand)]
    command: Command,

    #[arg(short, long, global = true)]
    verbose: bool,

    /// 工作线程数（默认取 PIP_MIRROR_THREADS，否则 min(CPU 核心数, 4)）
    #[arg(short = 't', long, global = true)]
    threads: Option<usize>,
}

#[derive(Subcommand)]
enum Command {
    /// 增量同步: wheel + Python 解释器, 产 incremental_*.tar.zst
    Sync {
        #[arg(short = 'c', long)]
        config: Option<PathBuf>,
        #[arg(short, long, num_args = 1..)]
        packages: Option<Vec<String>>,
        #[arg(long)]
        no_deps: bool,
        /// 仅解析依赖，不下载文件
        #[arg(long)]
        dry_run: bool,
        /// 只解析并写入 pip-mirror.lock，不下载文件
        #[arg(long, conflicts_with_all = ["from_lock", "dry_run"])]
        resolve_only: bool,
        /// 跳过解析，从已有 lock 文件下载
        #[arg(long, value_name = "PATH", conflicts_with = "resolve_only")]
        from_lock: Option<PathBuf>,
    },
    /// 全量同步: 清空仓库 → 重拉 → 产 mirror.tar.zst + mirror.sha256
    SyncFull {
        #[arg(short = 'c', long)]
        config: Option<PathBuf>,
        #[arg(short, long, num_args = 1..)]
        packages: Option<Vec<String>>,
        #[arg(long)]
        no_deps: bool,
        /// 仅解析依赖，不下载文件
        #[arg(long)]
        dry_run: bool,
        /// 只解析并写入 pip-mirror.lock，不下载文件
        #[arg(long, conflicts_with_all = ["from_lock", "dry_run"])]
        resolve_only: bool,
        /// 跳过解析，从已有 lock 文件下载
        #[arg(long, value_name = "PATH", conflicts_with = "resolve_only")]
        from_lock: Option<PathBuf>,
    },
    /// 启动 HTTP 服务 (PEP 503/691)
    Serve {
        #[arg(short = 'c', long)]
        config: Option<PathBuf>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// 合并增量包到本地仓库
    ImportIncremental {
        archive: PathBuf,
        #[arg(short = 'c', long)]
        config: Option<PathBuf>,
        #[arg(long)]
        no_reindex: bool,
        #[arg(long)]
        strict: bool,
    },
    /// 查看访问日志统计
    AccessLog {
        #[arg(short = 'c', long)]
        config: Option<PathBuf>,
        #[arg(short = 'n', long, default_value = "20")]
        limit: usize,
    },
    /// 生成示例配置文件
    Init {
        #[arg(short = 'o', long, default_value = "pip-mirror.toml")]
        output: PathBuf,
    },
    /// 打包已下载的仓库：重建索引，产出 mirror.tar.zst + mirror.sha256
    Pack {
        #[arg(short = 'c', long)]
        config: Option<PathBuf>,
    },
}

impl Command {
    fn config_path(&self) -> Option<&Path> {
        match self {
            Command::Sync { config, .. }
            | Command::SyncFull { config, .. }
            | Command::Serve { config, .. }
            | Command::ImportIncremental { config, .. }
            | Command::AccessLog { config, .. }
            | Command::Pack { config } => config.as_deref(),
            Command::Init { .. } => None,
        }
    }
}

async fn cmd_sync_d(
    c: Option<PathBuf>,
    p: Option<Vec<String>>,
    options: pip_mirror::sync_cmd::SyncOptions,
    verbose: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    cmd_sync(c.as_deref(), p, options, verbose).await
}
async fn cmd_sync_full_d(
    c: Option<PathBuf>,
    p: Option<Vec<String>>,
    options: pip_mirror::sync_cmd::SyncOptions,
    verbose: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    cmd_sync_full(c.as_deref(), p, options, verbose).await
}

fn sync_options(
    no_deps: bool,
    dry_run: bool,
    resolve_only: bool,
    from_lock: Option<PathBuf>,
) -> pip_mirror::sync_cmd::SyncOptions {
    pip_mirror::sync_cmd::SyncOptions {
        no_deps,
        dry_run,
        resolve_only,
        from_lock,
    }
}
async fn cmd_serve_d(
    c: Option<PathBuf>,
    h: Option<String>,
    p: Option<u16>,
) -> Result<(), Box<dyn std::error::Error>> {
    cmd_serve(c.as_deref(), h, p).await
}

async fn try_sync(
    cmd: Command,
    verbose: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::Sync {
        config,
        packages,
        no_deps,
        dry_run,
        resolve_only,
        from_lock,
    } = cmd
    {
        return cmd_sync_d(
            config,
            packages,
            sync_options(no_deps, dry_run, resolve_only, from_lock),
            verbose,
        )
        .await;
    }
    try_sync_full(cmd, verbose).await
}
async fn try_sync_full(
    cmd: Command,
    verbose: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::SyncFull {
        config,
        packages,
        no_deps,
        dry_run,
        resolve_only,
        from_lock,
    } = cmd
    {
        return cmd_sync_full_d(
            config,
            packages,
            sync_options(no_deps, dry_run, resolve_only, from_lock),
            verbose,
        )
        .await;
    }
    try_serve(cmd, verbose).await
}
async fn try_serve(
    cmd: Command,
    verbose: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::Serve { config, host, port } = cmd {
        return cmd_serve_d(config, host, port).await;
    }
    try_import(cmd, verbose).await
}
async fn try_import(
    cmd: Command,
    verbose: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::ImportIncremental {
        archive,
        config,
        no_reindex,
        strict,
    } = cmd
    {
        return cmd_import_incremental(
            &archive,
            config.as_deref(),
            no_reindex,
            strict,
            verbose,
        )
        .await;
    }
    try_access(cmd).await
}
async fn try_access(cmd: Command) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::AccessLog { config, limit } = cmd {
        return cmd_access_log(config.as_deref(), limit);
    }
    try_init(cmd).await
}
async fn try_init(cmd: Command) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::Init { output } = cmd {
        return cmd_init(&output);
    }
    try_pack(cmd).await
}

async fn try_pack(cmd: Command) -> Result<(), Box<dyn std::error::Error>> {
    if let Command::Pack { config } = cmd {
        return cmd_pack(config.as_deref()).await;
    }
    Ok(())
}

/// 解析工作线程数：CLI 参数 > `PIP_MIRROR_THREADS` 环境变量 > 配置 >
/// `min(CPU 核心数, 4)`。
fn resolve_threads(
    cli_threads: Option<usize>,
    config_threads: Option<usize>,
) -> usize {
    if let Some(n) = cli_threads.filter(|n| *n > 0) {
        return n;
    }
    if let Ok(raw) = std::env::var("PIP_MIRROR_THREADS")
        && let Ok(n) = raw.trim().parse::<usize>()
        && n > 0
    {
        return n;
    }
    if let Some(n) = config_threads.filter(|n| *n > 0) {
        return n;
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    cpus.min(4)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    pip_mirror::logging::init(cli.verbose);
    let verbose = cli.verbose;
    let config_threads = match &cli.command {
        Command::Init { .. } => None,
        _ => pip_mirror::config::Config::load(cli.command.config_path())
            .ok()
            .and_then(|config| config.runtime_threads),
    };
    let threads = resolve_threads(cli.threads, config_threads);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()?;
    runtime.block_on(try_sync(cli.command, verbose))
}

// ── command implementations ──

use pip_mirror::pack_cmd::cmd_pack;
use pip_mirror::sync_cmd::{cmd_import_incremental, cmd_sync, cmd_sync_full};

async fn cmd_serve(
    config_path: Option<&std::path::Path>,
    host: Option<String>,
    port: Option<u16>,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = pip_mirror::config::Config::load(config_path)?;
    let h = host.unwrap_or(config.server_host);
    let p = port.unwrap_or(config.server_port);
    pip_mirror::server::start_server(
        &h,
        p,
        config.repository_dir,
        config.targets,
    )
    .await?;
    Ok(())
}

fn print_access_ips(logger: &pip_mirror::access_log::AccessLogger) {
    for (ip, count) in logger.get_top_ips(10) {
        info!("  {ip}: {count} 次");
    }
}

fn print_access_recent(
    logger: &pip_mirror::access_log::AccessLogger,
    limit: usize,
) {
    for r in logger.get_recent(limit) {
        info!(
            "  [{}] {} {} {} {}",
            r.timestamp, r.client_ip, r.method, r.path, r.status_code
        );
    }
}

fn cmd_access_log(
    config_path: Option<&std::path::Path>,
    limit: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = pip_mirror::config::Config::load(config_path)?;
    let db_path = config.repository_dir.join(".access_log.db");
    if !db_path.exists() {
        tracing::warn!("访问日志数据库不存在: {}", db_path.display());
        return Ok(());
    }
    let logger = pip_mirror::access_log::AccessLogger::open(&db_path)?;
    let s = logger.get_summary();
    info!(
        "总请求数: {}\n成功请求: {}\n独立 IP 数: {}",
        s.total_requests, s.successful_requests, s.unique_ips
    );
    print_access_ips(&logger);
    print_access_recent(&logger, limit);
    Ok(())
}

const INIT_TEMPLATE: &str = r#"packages = [
    "requests",
    "gradio",
    "markitdown[pptx,docx,xls,xlsx,pdf]",
]
repository_dir = "./packages"
incremental_dir = "./incremental"
pypi_url = "https://pypi.org"
# 可选：备用镜像池，按顺序 fallback，每个镜像失败后再重试一次
# pypi_urls = [
#     "https://mirrors.ustc.edu.cn/pypi/simple",
# ]
index_url = "https://mirrors.ustc.edu.cn/pypi/simple"
include_source = false
resolve_workers = 8
metadata_workers = 32
sdist_workers = 2
download_workers = 8
top_versions_per_package = 5
adjacent_versions_per_side = 2
allow_prerelease = false
linux_max_glibc = "2.39"
server_host = "127.0.0.1"
server_port = 8080
"#;

fn cmd_init(
    output: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if output.exists() {
        return Err(format!("文件已存在: {}", output.display()).into());
    }
    std::fs::write(output, INIT_TEMPLATE)?;
    info!("示例配置已生成: {}", output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use pip_mirror::sync_cmd::cli_packages_to_specs;

    #[test]
    fn test_cli_packages_to_specs_redacts_url_in_error() {
        let url = "https://user:pass@example.com/foo.whl?token=secret";
        let err = cli_packages_to_specs(Some(vec![url.to_string()]))
            .expect_err("should fail");
        assert!(
            !err.contains("user:pass"),
            "error leaked credentials: {err}"
        );
        assert!(!err.contains("token=secret"), "error leaked token: {err}");
        assert!(
            err.contains("example.com/foo.whl"),
            "error should keep host/path for user context: {err}"
        );
    }
}
