# pip-mirror __VERSION__ 内网部署说明

交付物是单个离线包 `pip-mirror-__VERSION__.tar.zst`，顶层目录 `pip-mirror-__VERSION__/`，内含静态二进制、systemd unit、配置、源码、部署说明与仓库数据。内网目标目录固定为 `/root/pip-mirror`，运行使用 systemd 和 HTTP，不依赖 Docker、Rust、编译器或互联网。

## 目录布局

交付包内容：

```text
pip-mirror-__VERSION__.tar.zst
pip-mirror-__VERSION__.tar.zst.sha256
```

解压后的顶层结构：

```text
pip-mirror-__VERSION__/
├── deploy/
│   ├── bin/pip-mirror
│   ├── pip-mirror.service
│   ├── pip-mirror.toml
│   ├── .env.example
│   ├── 部署说明-__VERSION__.md
│   └── source/
└── data/
    └── packages/
        ├── simple/
        ├── python-builds/
        └── .store.db
```

内网项目根固定为 `/root/pip-mirror`：

```text
/root/pip-mirror/
├── pip-mirror-__VERSION__.tar.zst
├── pip-mirror-__VERSION__.tar.zst.sha256
├── deploy/
├── data/
└── backups/
```

`deploy/` 与 `data/` 分离；升级只覆盖 `deploy/`，不会碰 `data/` 和 `deploy/.env`。

## 同机服务共存检查

首次部署与升级前执行：

```bash
systemctl cat pip-mirror.service 2>/dev/null || true
ss -ltn '( sport = :8080 )'
```

已有同名服务或端口被其他项目占用时先停止。更换端口时修改 `/root/pip-mirror/deploy/.env` 的 `PIP_MIRROR_PORT`，并同步调整客户端地址和防火墙。数据目录必须位于本项目 `/root/pip-mirror/data`，不得指向其他项目。

## 首次部署

顺序固定：校验并解压交付包 → 准备目录与运行用户 → 复制程序与数据 → 配置 `.env` → 安装并启动。

```bash
sudo mkdir -p /root/pip-mirror/{deploy,data,backups}
sudo cp pip-mirror-__VERSION__.tar.zst pip-mirror-__VERSION__.tar.zst.sha256 /root/pip-mirror/
cd /root/pip-mirror
sha256sum -c pip-mirror-__VERSION__.tar.zst.sha256
sudo tar --zstd -xf pip-mirror-__VERSION__.tar.zst
sudo cp -a pip-mirror-__VERSION__/deploy/. deploy/
sudo cp -a pip-mirror-__VERSION__/data/. data/
```

### 1. 创建运行用户

默认 UID/GID 均为 961；若已被其他项目占用，选择空闲 UID/GID，并相应修改 `useradd`、`groupadd` 和后续 `chown` 命令。

```bash
getent group pipmirror >/dev/null || sudo groupadd --system --gid 961 pipmirror
id pipmirror >/dev/null 2>&1 || sudo useradd --system --uid 961 --gid 961 \
  --home-dir /root/pip-mirror --shell /usr/sbin/nologin pipmirror
sudo chown -R 961:961 /root/pip-mirror/deploy /root/pip-mirror/data
```

`/root` 默认权限为 700 时，`pipmirror` 无法进入 `/root/pip-mirror`，需授予穿越权限：

```bash
sudo setfacl -m u:pipmirror:x /root 2>/dev/null || sudo chmod o+x /root
```

### 2. 配置环境变量

```bash
cd /root/pip-mirror/deploy
sudo cp .env.example .env
sudo chown 961:961 .env
```

| 变量 | 默认值 | 填写说明 |
|---|---|---|
| `PIP_MIRROR_HOST` | `0.0.0.0` | 监听内网所有地址；仅本机调试时改为 `127.0.0.1` |
| `PIP_MIRROR_PORT` | `8080` | 与其他项目冲突时改成空闲端口 |
| `PIP_MIRROR_THREADS` | `2` | HTTP 工作线程数，建议 2 到 4 |

systemd 按字面值读取 `.env`，`$` 无需转义；含空格的值使用双引号。运行配置 `pip-mirror.toml` 已固定 `/root/pip-mirror/data`，无需修改。

### 3. 安装并启动服务

```bash
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl enable --now pip-mirror.service
systemctl is-enabled pip-mirror.service
systemctl status pip-mirror.service --no-pager
curl -I http://127.0.0.1:8080/simple/
```

若修改了端口，检查命令中的 8080 一并替换。启动过程只读取本地文件并监听 HTTP，不访问互联网。

确认服务正常后删除解压目录：

```bash
sudo rm -rf /root/pip-mirror/pip-mirror-__VERSION__
```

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

先停止服务再备份，产物落在 `/root/pip-mirror/backups/`：

```bash
cd /root/pip-mirror
DATE=$(date +%Y%m%d)
sudo systemctl stop pip-mirror.service
sudo sh -c "tar -cf - -C /root/pip-mirror data | zstd -o /root/pip-mirror/backups/data.bak.__VERSION__.${DATE}.tar.zst"
sudo cp -a /root/pip-mirror/deploy /root/pip-mirror/backups/deploy.bak.__VERSION__.${DATE}
```

恢复指定备份：

```bash
cd /root/pip-mirror
sudo systemctl stop pip-mirror.service
sudo rm -rf data
sudo tar --zstd -xf backups/data.bak.__VERSION__.YYYYMMDD.tar.zst -C /root/pip-mirror
sudo chown -R 961:961 /root/pip-mirror/data
sudo systemctl start pip-mirror.service
```

本项目不捆绑 PostgreSQL、MySQL 或 Redis，没有数据库主版本迁移。

## 升级

顺序固定：共存检查 → 备份 → 解压 → 覆盖程序 → 补数据 → 启动。

```bash
cd /root/pip-mirror
sha256sum -c pip-mirror-__VERSION__.tar.zst.sha256
sudo tar --zstd -xf pip-mirror-__VERSION__.tar.zst
sudo cp -a pip-mirror-__VERSION__/deploy/. /root/pip-mirror/deploy/
sudo chown -R 961:961 /root/pip-mirror/deploy
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
```

若新版仓库数据也更新：

```bash
sudo cp -a pip-mirror-__VERSION__/data/packages/. /root/pip-mirror/data/packages/
sudo chown -R 961:961 /root/pip-mirror/data
```

启动并确认：

```bash
sudo systemctl start pip-mirror.service
systemctl status pip-mirror.service --no-pager
curl -I http://127.0.0.1:8080/simple/
```

覆盖 `deploy/` 不会删除既有 `.env`；不要用 `rm -rf deploy` 后再复制。确认新版稳定后，再删除解压目录和旧版本交付包。

## 回滚

1. 停止服务并备份当前 `data/` 与 `deploy/`。
2. 用旧版本 `deploy/` 覆盖 `/root/pip-mirror/deploy/`（保留 `.env`），恢复旧二进制、unit 与配置。
3. 安装旧 unit，`daemon-reload`，启动并验证。
4. 如需回到旧数据，按“恢复指定备份”还原 `data/`。

```bash
cd /root/pip-mirror
sudo systemctl stop pip-mirror.service
sudo cp -a backups/deploy.bak.OLD_VERSION.YYYYMMDD/. /root/pip-mirror/deploy/
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl start pip-mirror.service
```

## 增量升级包

增量升级包同时更新程序和仓库数据，不改变 `.env`、端口或数据目录布局。

### 外网机：一键导出

```bash
make incremental-bundle
```

默认读取 `incremental/` 下最新的 `incremental_*.tar.zst`，也可以指定载荷：

```bash
python3 scripts/package_incremental.py --archive incremental/incremental_20261214_095840.tar.zst
```

产物在 `dist/`：

```text
pip-mirror-<版本>-incremental-<YYYYMMDD_HHMMSS>.tar.zst
pip-mirror-<版本>-incremental-<YYYYMMDD_HHMMSS>.tar.zst.sha256
```

包内结构：

```text
pip-mirror-<版本>/
├── deploy/
│   ├── bin/pip-mirror
│   ├── pip-mirror.service
│   ├── pip-mirror.toml
│   ├── .env.example
│   ├── 部署说明-<版本>.md
│   ├── 增量说明-<版本>.md
│   └── source/
└── incremental/
    ├── incremental_<时间戳>.tar.zst
    └── incremental_<时间戳>.tar.zst.sha256
```

导出包不含 `.env`、`backups/`，也不含 `python-builds/`；解释器镜像更新需要走全量部署。

### 内网机：升级

把外层包和它的 `.sha256` 放到 `/root/pip-mirror/`，然后执行：

```bash
cd /root/pip-mirror
sha256sum -c pip-mirror-<版本>-incremental-<时间戳>.tar.zst.sha256
sudo tar --zstd -xf pip-mirror-<版本>-incremental-<时间戳>.tar.zst
cd /root/pip-mirror/pip-mirror-<版本>/incremental
sha256sum -c incremental_<时间戳>.tar.zst.sha256
```

升级前检查服务与磁盘：

```bash
systemctl is-enabled pip-mirror.service
curl -fsS http://127.0.0.1:8080/simple/ >/dev/null
df -h /root/pip-mirror/data
```

服务未启用、索引不可访问或空间不足时先处理，不要继续升级。

备份当前 `.store.db` 与 `deploy/`，然后停止服务：

```bash
sudo cp -a /root/pip-mirror/data/packages/.store.db \
  /root/pip-mirror/backups/store.db.bak.<时间戳>
sudo cp -a /root/pip-mirror/deploy \
  /root/pip-mirror/backups/deploy.bak.<版本>-<时间戳>
sudo systemctl stop pip-mirror.service
```

覆盖更新程序与配置，保留 `.env`：

```bash
cd /root/pip-mirror/pip-mirror-<版本>
sudo cp -a deploy/. /root/pip-mirror/deploy/
sudo chown -R 961:961 /root/pip-mirror/deploy
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
```

导入增量数据：

```bash
sudo -u pipmirror /root/pip-mirror/deploy/bin/pip-mirror import-incremental \
  /root/pip-mirror/pip-mirror-<版本>/incremental/incremental_<时间戳>.tar.zst \
  -c /root/pip-mirror/deploy/pip-mirror.toml
```

启动并验证：

```bash
sudo systemctl start pip-mirror.service
systemctl status pip-mirror.service --no-pager
curl -fsS http://127.0.0.1:8080/simple/<新增包名>/ | head
```

端口以 `.env` 的 `PIP_MIRROR_PORT` 为准。确认无误后删除解压目录，外层包归档或按需删除：

```bash
rm -rf /root/pip-mirror/pip-mirror-<版本>
```

### 回滚

```bash
sudo systemctl stop pip-mirror.service
sudo cp -a /root/pip-mirror/backups/deploy.bak.<版本>-<时间戳>/. /root/pip-mirror/deploy/
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo cp -a /root/pip-mirror/backups/store.db.bak.<时间戳> \
  /root/pip-mirror/data/packages/.store.db
sudo chown 961:961 /root/pip-mirror/data/packages/.store.db
sudo systemctl start pip-mirror.service
```

已解包的新 wheel 会保留，索引仍可正常服务；需要完全回到升级前，按“恢复指定备份”还原 `data/`。

### 基线约束

- `.store.db` 是增量载荷的一部分，导入会覆盖 `data/packages/.store.db`，升级前必须备份。
- 外网基线必须与内网同源；两边不要各自累积不同的增量。
- `import-incremental --strict` 目前只打印日志，不做完整性校验，不要依赖。
- 增量包不含 `python-builds/`，解释器镜像更新需要走全量部署。

## 变更日志

### __VERSION__

- 内网部署根目录改为 `/root/pip-mirror`，systemd unit 同步更新并移除会屏蔽 `/root` 的 `ProtectHome=true`。
- 全量交付物改为单文件 `pip-mirror-__VERSION__.tar.zst`，顶层目录 `pip-mirror-__VERSION__/`。
- 增量升级包改为完整交付包：包含新版本二进制、unit、配置、源码、部署说明与增量载荷。
- `.env` 变量无新增、改名或废弃；升级时不会覆盖既有 `.env`。
- 升级改为覆盖复制 `deploy/`，不再删除整个目录，避免丢失 `.env`。

## 运维

```bash
journalctl -u pip-mirror.service -n 100 --no-pager
sudo systemctl restart pip-mirror.service
```

日常增量升级见「增量升级包」。升级包含二进制，需要重启服务。
