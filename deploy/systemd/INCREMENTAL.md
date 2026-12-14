# pip-mirror __VERSION__ 增量升级包

本包同时更新程序与仓库数据，内网项目根固定为 `/root/pip-mirror`。升级需要重启服务。

## 包内容

- `deploy/`：静态二进制、systemd unit、运行配置、`.env.example`、部署说明、源码
- `incremental/__ARCHIVE__`：增量载荷（新 wheel 与更新后的 `.store.db`）
- `incremental/__ARCHIVE__.sha256`：载荷校验和

## 升级

把 `__BUNDLE__` 和同名 `.sha256` 放到 `/root/pip-mirror/`，在项目根执行：

```bash
cd /root/pip-mirror
sha256sum -c __BUNDLE__.sha256
tar --zstd -xf __BUNDLE__
cd /root/pip-mirror/pip-mirror-__VERSION__/incremental
sha256sum -c __ARCHIVE__.sha256
```

升级前检查、备份并停服务：

```bash
systemctl is-enabled pip-mirror.service
curl -fsS http://127.0.0.1:8080/simple/ >/dev/null
sudo cp -a /root/pip-mirror/data/packages/.store.db /root/pip-mirror/backups/store.db.bak.__STAMP__
sudo cp -a /root/pip-mirror/deploy /root/pip-mirror/backups/deploy.bak.__VERSION__-__STAMP__
sudo systemctl stop pip-mirror.service
```

覆盖更新程序与配置，保留 `.env`：

```bash
cd /root/pip-mirror/pip-mirror-__VERSION__
sudo cp -a deploy/. /root/pip-mirror/deploy/
sudo chown -R 961:961 /root/pip-mirror/deploy
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
```

导入增量数据：

```bash
sudo -u pipmirror /root/pip-mirror/deploy/bin/pip-mirror import-incremental \
  /root/pip-mirror/pip-mirror-__VERSION__/incremental/__ARCHIVE__ \
  -c /root/pip-mirror/deploy/pip-mirror.toml
```

启动并验证：

```bash
sudo systemctl start pip-mirror.service
systemctl status pip-mirror.service --no-pager
curl -fsS http://127.0.0.1:8080/simple/<新增包名>/ | head
```

确认无误后删除解压目录：

```bash
rm -rf /root/pip-mirror/pip-mirror-__VERSION__
```

## 回滚

```bash
sudo systemctl stop pip-mirror.service
sudo cp -a /root/pip-mirror/backups/deploy.bak.__VERSION__-__STAMP__/. /root/pip-mirror/deploy/
sudo install -m 644 /root/pip-mirror/deploy/pip-mirror.service /etc/systemd/system/pip-mirror.service
sudo systemctl daemon-reload
sudo cp -a /root/pip-mirror/backups/store.db.bak.__STAMP__ /root/pip-mirror/data/packages/.store.db
sudo chown 961:961 /root/pip-mirror/data/packages/.store.db
sudo systemctl start pip-mirror.service
```

## 注意

- 覆盖 `deploy/` 时不要删除整个目录，避免误删 `/root/pip-mirror/deploy/.env`。
- `.store.db` 是增量载荷的一部分，导入会覆盖 `data/packages/.store.db`，升级前已单独备份；新解包的 wheel 会保留。
- `import-incremental --strict` 目前只打印日志，不做完整性校验。
- 本包不含 `python-builds/`，解释器镜像更新需要走全量部署。
- 若 `/root` 权限为 700，运行用户 `pipmirror` 无法进入 `/root/pip-mirror`：执行 `sudo setfacl -m u:pipmirror:x /root`（无 `setfacl` 时用 `sudo chmod o+x /root`）。
