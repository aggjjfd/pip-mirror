# Changelog

## [1.4.0] - 2026-12-14

### Features

- 增量交付新增一键导出包：`make incremental-bundle` 生成带版本与时间戳的单文件 `.tar.zst`，内含静态二进制、unit、配置、源码、部署说明、增量载荷与校验和
- 全量交付改为单文件 `pip-mirror-<版本>.tar.zst`，顶层目录 `pip-mirror-<版本>/`
- 内网部署根目录改为 `/root/pip-mirror`，systemd unit 移除屏蔽 `/root` 的 `ProtectHome=true`
- 升级改为覆盖复制 `deploy/`，保留既有 `.env`
- 新增并发与超时配置：`runtime_threads`、`http_timeout_secs`、`hash_workers`、`download_python_builds`
- 修复 `sdist_workers` 在部分解析路径未生效的问题
- 修复 `deploy/systemd/pip-mirror.toml` 被 `.gitignore` 忽略、未纳入版本控制的问题

## [1.3.0] - 2026-12-08

### Features

- 普通同步自动生成 `pip-mirror.lock`，支持 `--resolve-only` 与 `--from-lock` 分阶段执行
- 源码包预取改为流式落盘缓存，独立 `sdist_workers` 并发并允许单包失败降级
- 使用 uv 的 PEP 440/508 与平台标签解析，增加 Linux aarch64 目标和 `exclude_packages`
- 镜像池按请求轮转，前端复制按钮修复
- 新增 systemd 离线交付包，固定版本、非 root 运行、启动零互联网请求

## [1.2.0] - 2026-06-23

### Features

- 配置 `packages` 支持 PEP 440 版本约束，例如 `numpy==2.5.0`、`geopandas[all]==5.0.0`、`numpy>=1.20,<2.0`

## [1.1.0] - 2026-06-23

### Features

- 支持配置多个 PyPI 镜像（`pypi_urls`），自动故障转移与请求重试
- 显式 URL whl 不会被镜像中间件重写，避免外部下载地址被误替换

## [1.0.0] - 2026-05-18

### Features

- 内网私有 PyPI 镜像服务（PEP 503 / PEP 691）
- 增量/全量同步 PyPI 包，支持指定目标环境（Python 版本 × OS × 架构）
- 依赖解析优化：求解缓存、前置剪枝与解析缓存
- 内嵌 uv 安装器（内网一键安装 uv，无需外网）
- Web 首页：包列表搜索、目标环境展示、pip/uv 使用方式一键复制
- 支持 `--dry-run` 参数，仅解析依赖不下载
- 支持 musl 静态编译，单二进制可执行
- python-builds 索引生成，uv python install 内网可用

### Infrastructure

- E2E 集成测试（四种模式覆盖 Linux / Windows）
- GitHub Actions Release CI，自动编译 Linux + Windows 产物
