# pip-mirror __VERSION__ 内网部署说明

交付物是一个已解压的目录 `pip-mirror-__VERSION__/`，直接 `cp -a` 到目标位置即可，不需要解压。运行时使用 systemd 和 HTTP，不需要 Docker、Rust、编译器或互联网。

## 目录布局

交付目录：

```text
pip-mirror-__VERSION__/
├── deploy/                 → 复制到 /var/lib/pip-mirror/deploy
│   ├── bin/pip-mirror
│   ├── pip-mirror.service
│   ├── pip-mirror.toml
│   ├── .env.example
│   ├── 部署说明-__VERSION__.md
│   └── source/
└── data/                   → 复制到 /var/lib/pip-mirror/data
    └── packages/
        ├── simple/
        ├── python-builds/
        └── .store.db
```

目标布局：

```text
/var/lib/pip-mirror/
├── deploy/
├── data/
└── backups/
```

交付目录内所有文件属主已设为 `961:961`（运行用户），不含 `.env` 和 `backups/`。

## 同机服务共存检查

首次部署与升级前执行：

```bash
systemctl cat pip-mirror.service 2>/dev/null || true
ss -ltn '( sport = :8080 )'
```

已有同名服务或端口被其他项目占用时先停止。更换端口时修改 `.env` 的 `PIP_MIRROR_PORT`，并同步调整客户端地址和防火墙。数据目录必须位于本项目 `/var/lib/pip-mirror/data`，不得指向其他项目。

## 首次部署

```bash
sudo mkdir -p /var/lib/pip-mirror/backups
sudo cp -a pip-mirror-__VERSION__/deploy pip-mirror-__VERSION__/data /var/lib/pip-mirror/
```

### 1. 创建运行用户

默认 UID/GID 均为 961；若已被其他项目占用，选择空闲 UID/GID，并相应修改 `useradd`、`groupadd` 和后续 `chown` 命令。

```bash
getent group pipmirror >/dev/null || sudo groupadd --system --gid 961 pipmirror
id pipmirror >/dev/null 2>&1 || sudo useradd --system --uid 961 --gid 961 \
  --home-dir /var/lib/pip-mirror --shell /usr/sbin/nologin pipmirror
sudo chown -R 961:961 /var/lib/pip-mirror/data
```

### 2. 配置环境变量

```bash
cd /var/lib/pip-mirror/deploy
sudo cp .env.example .env
sudo chown 961:961 .env
```

| 变量 | 默认值 | 填写说明 |
|---|---|---|
| `PIP_MIRROR_HOST` | `0.0.0.0` | 监听内网所有地址；仅本机调试时改为 `127.0.0.1` |
| `PIP_MIRROR_PORT` | `8080` | 与其他项目冲突时改成空闲端口 |
| `PIP_MIRROR_THREADS` | `2` | HTTP 工作线程数，建议 2 到 4 |

systemd 按字面值读取 `.env`，`$` 无需转义；含空格的值使用双引号。运行配置 `pip-mirror.toml` 已固定离线数据目录，无需修改。

### 3. 安装并启动服务

```bash
sudo install -m 644 /var/lib/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl enable --now pip-mirror.service
systemctl is-enabled pip-mirror.service
systemctl status pip-mirror.service --no-pager
curl -I http://127.0.0.1:8080/simple/
```

若修改了端口，检查命令中的 8080 一并替换。启动过程只读取本地文件并监听 HTTP，不访问互联网。

## 客户端配置

```bash
pip config set global.index-url http://<内网IP>:8080/simple
pip config set global.trusted-host <内网IP>
```

uv 使用：

```bash
export UV_DEFAULT_INDEX=http://<内网IP>:8080/simple
export UV_PYTHON_DOWNLOADS_JSON_URL=http://<内网IP>:8080/python-builds/index.json
```

## 升级前备份

先停止服务再备份，产物落在 `backups/`：

```bash
cd /var/lib/pip-mirror
sudo systemctl stop pip-mirror.service
tar -cf - data | zstd -o backups/data.bak.__VERSION__.$(date +%Y%m%d).tar.zst
```

恢复指定备份：

```bash
cd /var/lib/pip-mirror
sudo systemctl stop pip-mirror.service
sudo rm -rf data
tar -xf backups/data.bak.__VERSION__.YYYYMMDD.tar.zst
sudo chown -R 961:961 data
sudo systemctl start pip-mirror.service
```

本项目不捆绑 PostgreSQL、MySQL 或 Redis，没有数据库主版本迁移。

## 升级

顺序固定：共存检查 → 备份 → 复制程序 → 补 `.env` → 启动。

复制程序时只覆盖 `deploy/`，`data/` 和 `.env` 保持不动：

```bash
cd /var/lib/pip-mirror
sudo systemctl stop pip-mirror.service
# 备份 data/ 后：
sudo rm -rf deploy
sudo cp -a pip-mirror-__VERSION__/deploy /var/lib/pip-mirror/
sudo install -m 644 deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl start pip-mirror.service
systemctl status pip-mirror.service --no-pager
```

若新版仓库数据也更新，再执行：

```bash
sudo cp -a pip-mirror-__VERSION__/data/packages/. /var/lib/pip-mirror/data/packages/
sudo chown -R 961:961 /var/lib/pip-mirror/data
```

确认新版稳定后，才删除旧版本目录。

## 回滚

1. 停止服务并备份当前 `data/`。
2. 用旧版本目录覆盖 `deploy/`，恢复旧二进制、unit 与配置。
3. 按旧版“变更日志”调整 `.env`，不得保留已废弃变量。
4. 如需回到旧数据，按“恢复指定备份”还原。
5. 安装旧 unit，`daemon-reload`，启动并验证。

```bash
cd /var/lib/pip-mirror
sudo systemctl stop pip-mirror.service
sudo rm -rf deploy
sudo cp -a pip-mirror-OLD_VERSION/deploy /var/lib/pip-mirror/
sudo install -m 644 deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl start pip-mirror.service
```

## 增量更新（仅仓库数据）

只新增或更新 Python 包、不更换二进制和 systemd unit 时使用本节。更换二进制走「升级」一节。

### 外网机：一键导出

```bash
make incremental-bundle
```

默认读取 `incremental/` 下最新的 `incremental_*.tar.zst`，也可以指定载荷：

```bash
python3 scripts/package_incremental.py --archive incremental/incremental_20261214_171500.tar.zst
```

产物在 `dist/`：

```text
pip-mirror-<版本>-incremental-<YYYYMMDD_HHMMSS>.tar.zst
pip-mirror-<版本>-incremental-<YYYYMMDD_HHMMSS>.tar.zst.sha256
```

包内结构：

```text
pip-mirror-<版本>-incremental-<时间戳>/
├── incremental_<时间戳>.tar.zst
├── incremental_<时间戳>.tar.zst.sha256
└── 增量说明-<版本>.md
```

导出包不含 `.env`、`data/`、`backups/`，也不含 `python-builds/`；解释器镜像更新需要走全量部署。顶层目录带应用名、版本和时间戳，可直接归档。

### 内网机：校验与导入

把外层包和它的 `.sha256` 放到 `/var/lib/pip-mirror/`，然后执行：

```bash
cd /var/lib/pip-mirror
sha256sum -c pip-mirror-<版本>-incremental-<时间戳>.tar.zst.sha256
sudo tar --zstd -xf pip-mirror-<版本>-incremental-<时间戳>.tar.zst
cd pip-mirror-<版本>-incremental-<时间戳>/
sha256sum -c incremental_<时间戳>.tar.zst.sha256
```

导入前检查服务与空间：

```bash
systemctl is-enabled pip-mirror.service
curl -fsS http://127.0.0.1:8080/simple/ >/dev/null
df -h /var/lib/pip-mirror/data
```

服务未启用、索引不可访问或空间不足时先处理，不要继续导入。

备份当前 `.store.db`：

```bash
sudo cp -a /var/lib/pip-mirror/data/packages/.store.db \
  /var/lib/pip-mirror/backups/store.db.bak.<时间戳>
```

执行导入：

```bash
sudo -u pipmirror /var/lib/pip-mirror/deploy/bin/pip-mirror import-incremental \
  "$PWD/incremental_<时间戳>.tar.zst" -c /var/lib/pip-mirror/deploy/pip-mirror.toml
```

导入会自动重建索引，服务无需重启。验证新增包可见：

```bash
curl -fsS http://127.0.0.1:8080/simple/<新增包名>/ | head
```

端口以 `.env` 的 `PIP_MIRROR_PORT` 为准。

确认导入成功后删除解压目录；外层包移到 `backups/` 归档或按需删除：

```bash
cd /var/lib/pip-mirror
rm -rf pip-mirror-<版本>-incremental-<时间戳>
```

### 回滚

```bash
sudo systemctl stop pip-mirror.service
sudo cp -a /var/lib/pip-mirror/backups/store.db.bak.<时间戳> \
  /var/lib/pip-mirror/data/packages/.store.db
sudo chown 961:961 /var/lib/pip-mirror/data/packages/.store.db
sudo systemctl start pip-mirror.service
```

新 wheel 会保留，索引仍可正常服务。需要完全回到导入前，按「恢复指定备份」还原 `data/`。

### 基线约束

- `.store.db` 是增量载荷的一部分，导入会覆盖 `data/packages/.store.db`。这是本流程对“包内不含数据”的例外，导入前必须备份。
- 增量包内的 `.store.db` 会覆盖内网现有文件，外网基线必须与内网同源；两边不要各自累积不同的增量。
- `import-incremental --strict` 目前只打印日志，不做完整性校验，不要依赖。
- 导入前确认 `data/` 剩余空间足够容纳新 wheel。

## 变更日志

### __VERSION__

- 新增 `.env`：`PIP_MIRROR_HOST=0.0.0.0`、`PIP_MIRROR_PORT=8080`、`PIP_MIRROR_THREADS=2`。
- 无改名或废弃变量。
- 交付物由 tar 包改为已解压目录，安装方式为 `cp -a`。
- 使用 systemd 直接运行；不包含 Docker Compose、容器网络或有状态后端服务。
- 新增「增量更新（仅仓库数据）」章节：外网 `make incremental-bundle` 导出单文件包，内网校验后导入。

## 运维

```bash
journalctl -u pip-mirror.service -n 100 --no-pager
sudo systemctl restart pip-mirror.service
```

日常增量更新（校验、备份、导入、回滚）见「增量更新（仅仓库数据）」。服务无需重启。
