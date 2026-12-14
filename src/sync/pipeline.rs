use std::path::PathBuf;

use crate::config::{Config, PackageSpec};
use crate::http::HttpClient;
use crate::progress::ProgressHandle;
use crate::resolver::plan::DependencyPlan;
use crate::resolver::resolve::ResolveError;
use crate::sync::phases::{
    DownloadPhase, FinalizePhase, PlanPhase, RecordPhase, SyncOutcome,
    emit_phase_finished, emit_phase_started,
};

#[derive(Debug)]
pub enum SyncError {
    Resolve(ResolveError),
    Other(Box<dyn std::error::Error>),
    Message(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::Resolve(e) => write!(f, "{e}"),
            SyncError::Other(e) => write!(f, "{e}"),
            SyncError::Message(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<ResolveError> for SyncError {
    fn from(value: ResolveError) -> Self {
        SyncError::Resolve(value)
    }
}

impl From<Box<dyn std::error::Error>> for SyncError {
    fn from(value: Box<dyn std::error::Error>) -> Self {
        SyncError::Other(value)
    }
}

impl From<String> for SyncError {
    fn from(value: String) -> Self {
        SyncError::Message(value)
    }
}

pub struct SyncPipeline {
    config: Config,
    client: HttpClient,
    pkgs: Vec<PackageSpec>,
    no_deps: bool,
    dry_run: bool,
    download_python_builds: bool,
    lock_path: Option<PathBuf>,
    resolve_only: bool,
    from_lock: Option<PathBuf>,
    clean_repository: bool,
}

impl SyncPipeline {
    pub fn new(
        config: &Config,
        client: HttpClient,
        pkgs: &[PackageSpec],
    ) -> Self {
        Self {
            config: config.clone(),
            client,
            pkgs: pkgs.to_vec(),
            no_deps: false,
            dry_run: false,
            download_python_builds: false,
            lock_path: None,
            resolve_only: false,
            from_lock: None,
            clean_repository: false,
        }
    }

    pub fn no_deps(mut self, value: bool) -> Self {
        self.no_deps = value;
        self
    }

    pub fn dry_run(mut self, value: bool) -> Self {
        self.dry_run = value;
        self
    }

    pub fn download_python_builds(mut self, value: bool) -> Self {
        self.download_python_builds = value;
        self
    }

    pub fn lock_path(mut self, value: PathBuf) -> Self {
        self.lock_path = Some(value);
        self
    }

    pub fn resolve_only(mut self, value: bool) -> Self {
        self.resolve_only = value;
        self
    }

    pub fn from_lock(mut self, value: Option<PathBuf>) -> Self {
        self.from_lock = value;
        self
    }

    pub fn clean_repository(mut self, value: bool) -> Self {
        self.clean_repository = value;
        self
    }

    pub async fn run(
        self,
        progress: Option<ProgressHandle>,
    ) -> Result<SyncOutcome, SyncError> {
        emit_phase_started(&progress, "plan", Some(self.pkgs.len() as u64));
        let plan = self.resolve_plan(progress.clone()).await?;
        emit_phase_finished(
            &progress,
            "plan",
            format!("{} 个计划文件", plan.planned_files.len()),
        );
        if self.resolve_only {
            return Ok(SyncOutcome::default());
        }
        if self.clean_repository && !self.dry_run {
            crate::sync::clean_repo(&self.config.repository_dir)?;
        }
        self.download_plan(&plan, progress).await
    }

    async fn resolve_plan(
        &self,
        progress: Option<ProgressHandle>,
    ) -> Result<DependencyPlan, SyncError> {
        if let Some(path) = &self.from_lock {
            let plan = crate::lock::LockFile::load(
                path,
                &self.config,
                &self.pkgs,
                self.no_deps,
            )?;
            tracing::info!("已从 lock 加载解析结果: {}", path.display());
            return Ok(plan);
        }
        let cache_dir = self
            .lock_path
            .as_deref()
            .map(crate::lock::cache_dir)
            .unwrap_or_else(|| {
                self.config
                    .repository_dir
                    .join(crate::lock::SDIST_CACHE_DIR)
            });
        let plan = PlanPhase::run_with_sdist_cache(
            &self.config,
            &self.client,
            &self.pkgs,
            self.no_deps,
            &cache_dir,
            progress,
        )
        .await?;
        if let Some(path) = &self.lock_path {
            crate::lock::LockFile::save(
                path,
                &self.config,
                &self.pkgs,
                self.no_deps,
                &plan,
            )?;
            tracing::info!("解析清单已写入: {}", path.display());
        }
        Ok(plan)
    }

    async fn download_plan(
        &self,
        plan: &DependencyPlan,
        progress: Option<ProgressHandle>,
    ) -> Result<SyncOutcome, SyncError> {
        let repo = &self.config.repository_dir;
        emit_phase_started(
            &progress,
            "download",
            Some(plan.planned_files.len() as u64),
        );
        let result = DownloadPhase::run(
            &self.config,
            &self.client,
            plan,
            self.dry_run,
            progress.clone(),
        )
        .await?;

        if !self.dry_run {
            RecordPhase::run(repo, &result, self.config.hash_workers).await?;
            FinalizePhase::run(
                repo,
                &self.client,
                self.download_python_builds,
                self.config.download_workers,
                progress.clone(),
            )
            .await?;
        }

        Ok(SyncOutcome {
            downloaded: result.downloaded,
            skipped: result.skipped,
            failed: result.failed,
        })
    }
}
