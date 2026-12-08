# pip-mirror __VERSION__ 内网部署说明

交付包为 `pip-mirror-__VERSION__.tar`。外层仅归档，内含已压缩的 `mirror.tar.zst`，不要再次压缩外层。
运行时使用 systemd 和 HTTP，不需要 Docker、Rust、编译器或互联网。

## 目录布局

以下命令统一使用 `/var/lib/pip-mirror` 作为项目根：

```text
/var/lib/pip-mirror/
├── pip-mirror-__VERSION__.tar
├── pip-mirror-__VERSION__.tar.sha256
├── deploy/
├── data/
│   └── packages/
└── backups/
```

`deploy/` 保存程序与配置，`data/` 保存仓库和访问记录，`backups/` 保存备份。发布包不包含 `.env`、`data/` 或 `backups/`，覆盖解压不会删除它们。

## 同机服务共存检查

首次部署与升级前执行：

```bash
systemctl cat pip-mirror.service 2>/dev/null || true
ss -ltn '( sport = :8080 )'
```

已有同名服务或端口被其他项目占用时先停止。更换端口时修改 `.env` 的 `PIP_MIRROR_PORT`，并同步调整客户端地址和防火墙。数据目录必须位于本项目 `/var/lib/pip-mirror/data`，不得指向其他项目。

## 首次部署

准备目录并校验发布包：

```bash
sudo mkdir -p /var/lib/pip-mirror/{deploy,data/packages,backups}
sudo chown -R "$USER:$USER" /var/lib/pip-mirror
cd /var/lib/pip-mirror
# 将 .tar 与 .tar.sha256 放到此目录后执行：
sha256sum -c pip-mirror-__VERSION__.tar.sha256
```

### 1. 解压程序与镜像数据

```bash
tar -xf pip-mirror-__VERSION__.tar -C deploy --strip-components=1
tar -xaf deploy/mirror.tar.zst -C data/packages
(cd deploy && sha256sum -c mirror.sha256)
```

### 2. 创建运行用户并设置权限

默认 UID/GID 均为 961；若已被其他项目占用，选择空闲 UID/GID，并相应修改 `useradd`、`groupadd` 和 `chown` 命令。

```bash
getent group pipmirror >/dev/null || sudo groupadd --system --gid 961 pipmirror
id pipmirror >/dev/null 2>&1 || sudo useradd --system --uid 961 --gid 961 \
  --home-dir /var/lib/pip-mirror --shell /usr/sbin/nologin pipmirror
sudo chown -R 961:961 data
```

### 3. 配置环境变量

```bash
cd deploy
cp .env.example .env
```

`.env` 变量：

| 变量 | 默认值 | 填写说明 |
|---|---|---|
| `PIP_MIRROR_HOST` | `0.0.0.0` | 监听内网所有地址；仅本机调试时改为 `127.0.0.1` |
| `PIP_MIRROR_PORT` | `8080` | 与其他项目冲突时改成空闲端口 |
| `PIP_MIRROR_THREADS` | `2` | HTTP 工作线程数，建议 2 到 4 |

systemd 按字面值读取 `.env`，`$` 无需转义；含空格的值使用双引号。运行配置 `pip-mirror.toml` 已固定离线数据目录，无需手工修改。

### 4. 安装并启动服务

```bash
sudo install -m 644 pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl enable --now pip-mirror.service
systemctl is-enabled pip-mirror.service
systemctl status pip-mirror.service --no-pager
curl -I http://127.0.0.1:8080/simple/
```

若修改了端口，将检查命令中的 8080 一并替换。启动过程只读取本地文件并监听 HTTP，不访问互联网。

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

在 `deploy/` 内执行。先停止写入，再备份；备份文件名包含版本和日期：

```bash
cd /var/lib/pip-mirror/deploy
sudo systemctl stop pip-mirror.service
tar -cf - ../data | zstd -o ../backups/data.bak.__VERSION__.$(date +%Y%m%d).tar.zst
```

恢复指定备份：

```bash
cd /var/lib/pip-mirror/deploy
sudo systemctl stop pip-mirror.service
tar -xf ../backups/data.bak.__VERSION__.YYYYMMDD.tar.zst -C ..
sudo chown -R 961:961 ../data
sudo systemctl start pip-mirror.service
```

本项目不捆绑 PostgreSQL、MySQL 或 Redis，没有数据库主版本迁移。仓库数据按上述文件级备份处理。

## 升级

严格按以下顺序操作：

1. 执行“同机服务共存检查”。
2. 停止服务并完成“升级前备份”。
3. 将新包及校验文件放入项目根，校验后覆盖解压到 `deploy/`。
4. 按下方“变更日志”补齐 `.env` 新增变量；旧 `.env` 不会被覆盖。
5. 安装新版 unit，执行 `daemon-reload` 并启动服务。
6. 验证客户端下载和 `systemctl status` 后，再删除上一版镜像包。

以 __VERSION__ 为例：

```bash
cd /var/lib/pip-mirror
sha256sum -c pip-mirror-__VERSION__.tar.sha256
tar -xf pip-mirror-__VERSION__.tar -C deploy --strip-components=1
# 若新版镜像数据也变化，再执行：
tar -xaf deploy/mirror.tar.zst -C data/packages
sudo install -m 644 deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo chown -R 961:961 data
sudo systemctl daemon-reload
sudo systemctl start pip-mirror.service
systemctl status pip-mirror.service --no-pager
```

确认新版稳定且上一版发布包已归档后，才删除 `deploy/` 内上一版的 `mirror.tar.zst` 和不再需要的二进制。备份是否删除由部署者决定。

## 回滚

1. 停止服务并备份当前数据。
2. 将旧版发布包覆盖解压到 `deploy/`，恢复旧二进制、unit 和镜像包。
3. 对照旧版“变更日志”调整 `.env`，不得保留已废弃变量。
4. 如需回到旧数据，按“恢复指定备份”还原。
5. 安装旧 unit，执行 `daemon-reload`，启动并验证服务。

```bash
cd /var/lib/pip-mirror/deploy
sudo systemctl stop pip-mirror.service
# 用实际旧版本号替换 OLD_VERSION
sudo tar -xf ../pip-mirror-OLD_VERSION.tar -C . --strip-components=1
sudo install -m 644 pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo systemctl start pip-mirror.service
```

## 变更日志

### __VERSION__

- 新增 `.env`：`PIP_MIRROR_HOST=0.0.0.0`、`PIP_MIRROR_PORT=8080`、`PIP_MIRROR_THREADS=2`。
- 无改名或废弃变量，无需删除旧变量。
- 使用 systemd 直接运行；不包含 Docker Compose、容器网络或有状态后端服务。
- 新增 `pip-mirror.lock` 作为外网解析与下载之间的固定清单。

## 运维

```bash
journalctl -u pip-mirror.service -n 100 --no-pager
sudo systemctl restart pip-mirror.service
```

日常增量包在 `deploy/` 内导入，服务无需重启：

```bash
./bin/pip-mirror import-incremental ./incremental_YYYYMMDD_HHMMSS.tar.zst -c ./pip-mirror.toml
```
