#!/usr/bin/env python3
"""制作 systemd 离线交付包：单文件 .tar.zst，顶层目录带应用名与版本号。"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
APP = "pip-mirror"
DEPLOY_ROOT = Path("/root/pip-mirror")
RUN_USER = (961, 961)
SOURCE_FILES = [
    "Cargo.toml",
    "Cargo.lock",
    "Makefile",
    "README.md",
    "CHANGELOG.md",
    "build.rs",
    "clippy.toml",
    "pip-mirror.example.toml",
    "pip-mirror.toml",
    "pip-mirror.lock",
    "rust-toolchain.toml",
    "rustfmt.toml",
]
SOURCE_DIRS = [".cargo", "assets", "deploy", "scripts", "src", "tests"]


def run(*args: str, cwd: Path = ROOT) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        args,
        cwd=cwd,
        check=True,
        text=True,
        capture_output=True,
    )


def app_version() -> str:
    with (ROOT / "Cargo.toml").open("rb") as handle:
        return tomllib.load(handle)["package"]["version"]


def verify_binary(target: str) -> Path:
    binary = ROOT / "target" / target / "release" / APP
    if not binary.is_file():
        raise RuntimeError(f"缺少发布二进制: {binary}")
    if "serve" not in run(str(binary), "--help").stdout:
        raise RuntimeError("发布二进制未通过 CLI 检查")
    binary_type = run("file", "-bL", str(binary)).stdout
    if "statically linked" not in binary_type and "static-pie linked" not in binary_type:
        raise RuntimeError(f"发布二进制不是静态链接: {binary_type.strip()}")
    return binary


def verify_repository() -> tuple[int, int]:
    lock_path = ROOT / "pip-mirror.lock"
    with lock_path.open("rb") as handle:
        lock = json.load(handle)
    if lock.get("version") != 1 or not lock.get("files"):
        raise RuntimeError("pip-mirror.lock 为空或版本不受支持")
    missing = [
        path
        for item in lock["files"]
        if not (path := ROOT / "packages" / "simple" / item["package_name"] / item["filename"]).is_file()
    ]
    if missing:
        examples = "\n".join(str(path) for path in missing[:5])
        raise RuntimeError(f"仓库缺少 {len(missing)} 个 lock 文件:\n{examples}")
    return len(lock["files"]), len(lock["top_packages"])


def copy_source(stage: Path) -> None:
    source = stage / "source"
    source.mkdir(parents=True)
    for name in SOURCE_FILES:
        shutil.copy2(ROOT / name, source / name)
    ignore = shutil.ignore_patterns("__pycache__", "*.pyc")
    for name in SOURCE_DIRS:
        shutil.copytree(ROOT / name, source / name, ignore=ignore)


def install_program(stage: Path, binary: Path, version: str) -> None:
    deploy = stage / "deploy"
    (deploy / "bin").mkdir(parents=True, exist_ok=True)
    shutil.copy2(binary, deploy / "bin" / APP)
    shutil.copy2(ROOT / "pip-mirror.service", deploy / "pip-mirror.service")
    for name in [".env.example", "pip-mirror.toml"]:
        shutil.copy2(ROOT / "deploy" / "systemd" / name, deploy / name)
    template = (ROOT / "deploy" / "systemd" / "DEPLOYMENT.md").read_text()
    (deploy / f"部署说明-{version}.md").write_text(template.replace("__VERSION__", version))
    copy_source(deploy)


def install_data(stage: Path) -> None:
    target = stage / "data" / "packages"
    target.mkdir(parents=True, exist_ok=True)
    for name in ["simple", "python-builds"]:
        source = ROOT / "packages" / name
        if source.is_dir():
            run("rsync", "-a", "--info=progress2", f"{source}/", f"{target}/{name}/")
    store_db = ROOT / "packages" / ".store.db"
    if store_db.is_file():
        run("rsync", "-a", str(store_db), str(target / ".store.db"))


def fix_ownership(stage: Path) -> None:
    """把属主改成运行用户；非 root 环境交给部署步骤处理。"""
    if os.geteuid() != 0:
        print("提示：非 root 运行，未修改属主；部署时按说明执行 chown")
        return
    for path in [stage / "data", stage / "deploy"]:
        run("chown", "-R", f"{RUN_USER[0]}:{RUN_USER[1]}", str(path))


def verify_deploy(deploy: Path, version: str) -> None:
    required = [
        deploy / "bin" / APP,
        deploy / "pip-mirror.service",
        deploy / ".env.example",
        deploy / f"部署说明-{version}.md",
        deploy / "source" / "src" / "main.rs",
    ]
    missing = [str(path) for path in required if not path.exists()]
    if missing:
        raise RuntimeError(f"交付目录缺少文件: {missing}")
    forbidden = list(deploy.rglob(".env"))
    if forbidden:
        raise RuntimeError(f"交付目录不得包含 .env: {forbidden}")
    with (deploy / "pip-mirror.toml").open("rb") as handle:
        config = tomllib.load(handle)
    if config["repository_dir"] != str(DEPLOY_ROOT / "data" / "packages"):
        raise RuntimeError("运行配置的数据目录不正确")
    for name in ["pip-mirror.toml", "pip-mirror.service", ".env.example"]:
        text = (deploy / name).read_text()
        if "https://" in text:
            raise RuntimeError(f"运行配置含外部 HTTPS 地址: {name}")
        if "/var/lib/pip-mirror" in text:
            raise RuntimeError(f"运行配置仍指向旧数据目录: {name}")
    unit = (deploy / "pip-mirror.service").read_text()
    if " serve " not in unit or " sync" in unit:
        raise RuntimeError("systemd 启动命令不是本地 serve")
    if "ProtectHome=true" in unit:
        raise RuntimeError("systemd unit 的 ProtectHome=true 会屏蔽 /root")


def verify_stage(stage: Path, version: str) -> None:
    verify_deploy(stage / "deploy", version)


def write_sha256(archive: Path) -> Path:
    digest = hashlib.sha256()
    with archive.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    sha_path = archive.with_name(f"{archive.name}.sha256")
    sha_path.write_text(f"{digest.hexdigest()}  {archive.name}\n")
    return sha_path


def verify_archive(archive: Path, version: str, with_data: bool) -> None:
    listing = run("tar", "--zstd", "-tf", str(archive)).stdout.splitlines()
    bundle_dir = f"{APP}-{version}"
    prefix = f"{bundle_dir}/"
    for entry in listing:
        if entry != bundle_dir and not entry.startswith(prefix):
            raise RuntimeError(f"归档条目不在顶层目录内: {entry}")
        if entry.endswith("/.env") or entry == ".env":
            raise RuntimeError(f"归档不得包含 .env: {entry}")
        if entry.endswith("/backups") or "/backups/" in entry:
            raise RuntimeError(f"归档不得包含 backups: {entry}")
    required = {
        f"{prefix}deploy/bin/{APP}",
        f"{prefix}deploy/pip-mirror.service",
        f"{prefix}deploy/pip-mirror.toml",
        f"{prefix}deploy/.env.example",
        f"{prefix}deploy/部署说明-{version}.md",
        f"{prefix}deploy/source/src/main.rs",
    }
    if with_data:
        required.add(f"{prefix}data/packages/.store.db")
    if not required.issubset(set(listing)):
        missing = sorted(required - set(listing))
        raise RuntimeError(f"交付包缺少文件: {missing}")


def make_archive(stage_parent: Path, version: str, archive: Path) -> None:
    if archive.exists():
        archive.unlink()
    run(
        "tar",
        "-C",
        str(stage_parent),
        "--zstd",
        "-cf",
        str(archive),
        f"{APP}-{version}",
    )


def main() -> None:
    parser = argparse.ArgumentParser(description="制作 pip-mirror systemd 离线交付包")
    parser.add_argument("--target", default="x86_64-unknown-linux-musl")
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    parser.add_argument("--skip-data", action="store_true", help="只生成 deploy，跳过仓库数据（测试用）")
    args = parser.parse_args()
    version = app_version()
    binary = verify_binary(args.target)
    if not args.skip_data:
        file_count, package_count = verify_repository()
    else:
        file_count, package_count = 0, 0

    dist = args.output
    dist.mkdir(parents=True, exist_ok=True)
    archive = dist / f"{APP}-{version}.tar.zst"
    staging = Path(tempfile.mkdtemp(prefix=f".{APP}-{version}-", dir=dist))
    try:
        stage = staging / f"{APP}-{version}"
        stage.mkdir()
        install_program(stage, binary, version)
        if not args.skip_data:
            install_data(stage)
        fix_ownership(stage)
        verify_stage(stage, version)
        make_archive(staging, version, archive)
    finally:
        shutil.rmtree(staging, ignore_errors=True)
    verify_archive(archive, version, with_data=not args.skip_data)
    sha_path = write_sha256(archive)
    size_mb = archive.stat().st_size / 1024 / 1024
    print(f"交付包: {archive} ({size_mb:.2f} MB)")
    print(f"校验文件: {sha_path}")
    if not args.skip_data:
        print(f"lock 文件 {file_count} 个，顶层包 {package_count} 个")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"发布失败: {error}") from error
