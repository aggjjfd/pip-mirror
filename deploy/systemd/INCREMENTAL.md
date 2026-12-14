# pip-mirror __VERSION__ 增量包

本包只更新仓库数据，不更换二进制、systemd unit 或 `.env`。导入后服务无需重启。

## 包内容

- `__ARCHIVE__`：增量载荷（新 wheel 与更新后的 `.store.db`）
- `__ARCHIVE__.sha256`：载荷校验和
- `增量说明-__VERSION__.md`：本文件

## 导入

如果尚未解压外层包，先在项目根执行：

```bash
cd /var/lib/pip-mirror
tar --zstd -xf __BUNDLE__
cd __BUNDLE_DIR__
```

校验载荷：

```bash
sha256sum -c __ARCHIVE__.sha256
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
  /var/lib/pip-mirror/backups/store.db.bak.__STAMP__
```

执行导入：

```bash
sudo -u pipmirror /var/lib/pip-mirror/deploy/bin/pip-mirror import-incremental \
  "$PWD/__ARCHIVE__" -c /var/lib/pip-mirror/deploy/pip-mirror.toml
```

导入会自动重建索引，无需重启服务。验证新增包可见：

```bash
curl -fsS http://127.0.0.1:8080/simple/<新增包名>/ | head
```

端口以 `.env` 的 `PIP_MIRROR_PORT` 为准。

确认导入成功后删除解压目录；外层包移到 `backups/` 归档或按需删除：

```bash
cd /var/lib/pip-mirror
rm -rf __BUNDLE_DIR__
```

## 回滚

导入前已备份 `.store.db`，需要回滚时：

```bash
sudo systemctl stop pip-mirror.service
sudo cp -a /var/lib/pip-mirror/backups/store.db.bak.__STAMP__ \
  /var/lib/pip-mirror/data/packages/.store.db
sudo chown 961:961 /var/lib/pip-mirror/data/packages/.store.db
sudo systemctl start pip-mirror.service
```

已解包的新 wheel 会保留，索引仍可正常服务；如需完全回到导入前，按升级章节恢复 `data/` 备份。

## 注意

- `import-incremental --strict` 目前只打印日志，不做完整性校验，不要依赖。
- `.store.db` 是增量载荷的一部分，导入会覆盖 `data/packages/.store.db`。这是本流程对“包内不含数据”的例外，导入前必须备份。
- 增量包内的 `.store.db` 会覆盖内网现有文件。外网基线必须与内网同源，两边不要各自独立累积。
- 导入前确认 `data/` 剩余空间足够容纳新 wheel。
- 本包不含 `python-builds/`，解释器镜像更新需要走全量部署。
