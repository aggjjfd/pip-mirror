# pip-mirror

面向内外网迁移的轻量私有 PyPI 镜像：  
外网机负责下载，内网机负责服务，客户端同时支持 `pip install` 与 `uv python install`。

## 生命周期（全量 + 增量）

```mermaid
flowchart LR
    A[外网机: 配置 packages] --> B[sync-full]
    B --> C[mirror.tar.zst + mirror.sha256]
    C --> D[拷贝到内网机]
    D --> E[验签并解压到 packages/]
    E --> F[serve/systemd 启动服务]
    F --> G[内网客户端 pip/uv 使用]
    G --> H[外网机日常 sync]
    H --> I[incremental_*.tar.zst]
    I --> J[拷贝到内网机]
    J --> K[import-incremental]
    K --> F
```

## 0. 准备

```bash
git clone https://github.com/aggjjfd/pip-mirror.git
cd pip-mirror
cargo build --release
./target/x86_64-unknown-linux-musl/release/pip-mirror --help
```

生成配置模板：

```bash
./target/x86_64-unknown-linux-musl/release/pip-mirror init -o pip-mirror.toml
```

最小配置示例（按需改包名）：

```toml
packages = ["requests", "openai", "playwright"]
repository_dir = "./packages"
incremental_dir = "./incremental"
include_source = true
resolve_workers = 8
metadata_workers = 32
sdist_workers = 2
download_workers = 8
server_host = "0.0.0.0"
server_port = 8080
```

并发与超时全部可配：`runtime_threads`（运行时线程，`-t` 与 `PIP_MIRROR_THREADS` 优先级更高）、`resolve_workers`、`metadata_workers`、`sdist_workers`、`download_workers`、`hash_workers`、`http_timeout_secs`，以及 `download_python_builds`。未配置 `runtime_threads` 时回退到 `min(CPU, 4)`。

说明：当前解释器镜像以 CPython 3.8-3.12 为主，默认不覆盖 3.13/3.14。`include_source = true` 时仅在无可用 wheel 且判定为纯 Python 回退条件满足时才会保留源码包；否则 warning 后跳过。

`packages` 条目按 PEP 508 语法解析，支持 extras、版本约束与环境标记（marker）：

```toml
packages = [
    "numpy",                                      # 包名
    "markitdown[pptx,docx]",                      # extras
    "numpy>=1.20,<2.0",                           # 版本约束
    "pywin32; sys_platform == 'win32'",           # 仅 Windows 目标同步
    "numpy[all]; platform_machine == 'aarch64'",  # 仅 aarch64 目标同步
]
```

marker 会针对每个 `targets` 中的目标环境求值：只有求值为真的目标才会为该包解析依赖与下载 wheel。同名包可以写多条不同 marker 的条目；但同一 marker 下重复给出不同的版本约束会报错。

## 0.1 目标环境（targets）

`targets` 决定为哪些 Python 版本、操作系统与架构同步 wheel。不配置时使用内置默认组合（Linux/Windows × CPython 3.8-3.12 × x86_64/aarch64）。

```toml
targets = [
    { python = "3.12", os = "linux", arch = "aarch64" },
    { python = "3.12", os = "windows", arch = "x64" },
]
```

- `os`：`linux` | `windows`
- `arch`：`x64` | `x86` | `aarch64`（`x86` 仅 Windows Python 3.8 支持）
- `linux_max_glibc` 只影响 Linux 目标：超过上限的 manylinux wheel 不会被选中。

也支持直接指定 whl URL（会读取其 METADATA 并参与依赖解析，等价于把它声明为顶层包）：

```toml
packages = [
    "requests",
    { url = "https://example.com/foo-1.0-py3-none-any.whl" },
    { url = "file:///opt/wheels/bar-1.0-py3-none-any.whl", sha256 = "abc..." },
]
```

## 1. 外网机首次全量下载

```bash
./target/x86_64-unknown-linux-musl/release/pip-mirror sync-full -c pip-mirror.toml
```

产物：`mirror.tar.zst` + `mirror.sha256`，以及可用 `pack` 单独重建的仓库索引。

## 2. 制作内网离线交付包

仓库下载完成后，一键产出 systemd 离线交付包：

```bash
make release
```

产物为 `dist/pip-mirror-<版本>.tar.zst` 和同名 `.sha256`，顶层目录 `pip-mirror-<版本>/`，内含 musl 静态二进制、systemd unit、`.env.example`、运行配置、源码、部署说明和 `data/packages` 仓库数据。打包会校验 lock 文件完整性、静态链接、顶层目录与禁止项。

内网项目根固定为 `/root/pip-mirror/{deploy,data,backups}`，以非 root 用户运行，启动过程不访问互联网。首次部署、升级、备份与回滚步骤见 `deploy/systemd/DEPLOYMENT.md`，交付包内附带对应版本说明。

## 3. 外网机日常增量下载

```bash
./target/x86_64-unknown-linux-musl/release/pip-mirror sync -c pip-mirror.toml
```

有新增时会生成 `incremental/incremental_*.tar.zst`；无新增则不产包。

交付给内网时不要直接拷这个载荷，先用 `make incremental-bundle` 封装成完整增量升级包，产物在 `dist/`。包内含静态二进制、unit、配置、源码、部署说明、增量载荷与校验和。具体步骤见 `deploy/systemd/DEPLOYMENT.md` 的「增量升级包」。

## 4. 内网机增量升级

把 `pip-mirror-<版本>-incremental-<时间戳>.tar.zst` 及 `.sha256` 放到 `/root/pip-mirror/`，按包内 `deploy/增量说明-<版本>.md` 校验、备份、覆盖 `deploy/`、导入载荷并重启服务。升级包含二进制，需要重启服务，升级后仓库与索引对客户端可见。

## 5. 客户端使用（内网）

`uv`：

```bash
export UV_DEFAULT_INDEX=http://<内网IP>:8080/simple
export UV_PYTHON_DOWNLOADS_JSON_URL=http://<内网IP>:8080/python-builds/index.json
uv python install 3.12
uv pip install requests
```

`pip`：

```bash
pip config set global.index-url http://<内网IP>:8080/simple
pip config set global.trusted-host <内网IP>
pip install requests
```

## 6. 推荐运行节奏

1. 首次：`sync-full` -> `make release` -> 传输 `pip-mirror-<版本>.tar.zst` -> 内网首次部署。
2. 日常：外网 `sync` -> `make incremental-bundle` -> 传输增量升级包 -> 内网按「增量说明」升级。
3. 大版本变更或灾备：重新走一次 `sync-full` + `make release` 全量链路。

## 7. 常用命令

```bash
./target/x86_64-unknown-linux-musl/release/pip-mirror sync-full -c pip-mirror.toml

./target/x86_64-unknown-linux-musl/release/pip-mirror sync -c pip-mirror.toml

./target/x86_64-unknown-linux-musl/release/pip-mirror import-incremental <incremental.tar.zst> -c pip-mirror.toml

./target/x86_64-unknown-linux-musl/release/pip-mirror serve -c pip-mirror.toml

./target/x86_64-unknown-linux-musl/release/pip-mirror access-log -n 30
```

## 8. 解析与下载分离

普通 `sync` / `sync-full` 都会先在配置文件同目录生成 `pip-mirror.lock`，再按清单下载。
lock 记录文件 URL、SHA256、大小、target 和解析配置指纹；预取的源码包保存在旁边的
`.sdist-cache/`，下载阶段直接复用。

```bash
# 只解析并生成 lock，不初始化仓库
pip-mirror sync -c pip-mirror.toml --resolve-only

# 校验当前配置与 lock 一致后，跳过解析直接下载
pip-mirror sync -c pip-mirror.toml --from-lock pip-mirror.lock
```

`sync-full` 同样支持这两个参数。包列表、target 或解析配置变化后，旧 lock 会被拒绝，
需重新运行 `--resolve-only`。lock 使用 JSON，可直接用 `jq` 查看。

## 9. 体积规划

仓库体积主要由三个乘数决定，和包的数量关系没直觉上那么大：

| 配置项 | 作用 | 典型影响 |
|---|---|---|
| `top_versions_per_package` | 每个包保留的最新版本数 | 线性放大 |
| `adjacent_versions_per_side` | 每个解出的版本前后各保留的版本数 | 线性放大（每侧） |
| `targets` | 每个版本要下载的架构数 | 线性放大 |

先用 dry-run 看总量，再决定怎么收：

```bash
pip-mirror sync -c pip-mirror.toml --dry-run
```

结尾会打印 `待下载文件清单（N 个，X.X GiB）`，每行带单文件大小，可直接按列排序找出大户。
注意 dry-run 不写 `.store.db`，但会写 `pip-mirror.lock` 和源码包缓存。

实际落地还需要额外空间：下载过程中的临时文件、`mirror.tar.zst` 打包。
建议盘上余量不小于清单体积的 1.5 倍。

### 排除不需要的依赖

有些包会拖进整套用不上的运行时。最典型的是 `torch`：它的 Linux wheel 无条件声明
`cuda-toolkit`、`nvidia-cudnn`、`triton` 等依赖（只判 `platform_system`，不判架构），
一套约 20 GiB。目标机器若不用 NVIDIA GPU（例如昇腾 NPU 走 CANN 版 torch），
这部分纯属浪费：

```toml
exclude_packages = ["nvidia-*", "cuda-*", "cuda_*", "triton*"]
```

被排除的包不会被下载，其依赖树也不会展开。规则匹配归一化后的包名（大小写、
`-`/`_` 不敏感），支持 `*` 通配。顶层 `packages` 里显式写出的包不受影响。

加这条规则前后，`torch; platform_machine == 'aarch64'` 在三个 target 下的实测体积：
20.5 GiB → 2.9 GiB。

## 10. CPU 占用控制

解析与下载的并发由配置项和线程数共同决定：

| 配置项 | 作用 |
|---|---|
| `resolve_workers` | 同时进行的依赖求解任务数 |
| `metadata_workers` | 同时进行的元数据 HTTP 请求数 |
| `sdist_workers` | 同时预取的源码包数，默认 2，独立于元数据并发 |
| `download_workers` | 同时进行的文件下载数 |

工作线程数用 `-t/--threads` 或环境变量 `PIP_MIRROR_THREADS` 指定；两者都没给时取
`min(CPU 核心数, 4)`。要让机器更空闲，就把两者一起调小：

```bash
./target/x86_64-unknown-linux-musl/release/pip-mirror -t 2 sync -c pip-mirror.toml
```
