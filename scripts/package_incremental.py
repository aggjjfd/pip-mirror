#!/usr/bin/env python3
"""把增量载荷连同发布产物封装成单文件交付包。"""

from __future__ import annotations

import argparse
import hashlib
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

import release_systemd as rs

ROOT = rs.ROOT
APP = rs.APP
INCREMENTAL_DIR = ROOT / "incremental"
NOTE_TEMPLATE = ROOT / "deploy" / "systemd" / "INCREMENTAL.md"
ARCHIVE_PATTERN = re.compile(r"incremental_(\d{8}_\d{6})\.tar\.zst")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def newest_archive() -> Path:
    candidates = sorted(
        INCREMENTAL_DIR.glob("incremental_*.tar.zst"),
        key=lambda path: path.name,
    )
    if not candidates:
        raise RuntimeError(f"{INCREMENTAL_DIR} 下没有 incremental_*.tar.zst")
    return candidates[-1]


def render_note(archive: Path, bundle: Path, stamp: str) -> str:
    template = NOTE_TEMPLATE.read_text()
    return (
        template.replace("__VERSION__", rs.app_version())
        .replace("__ARCHIVE__", archive.name)
        .replace("__BUNDLE__", bundle.name)
        .replace("__STAMP__", stamp)
    )


def verify_stage(stage: Path, version: str, archive: Path) -> None:
    rs.verify_deploy(stage / "deploy", version)
    required = [
        stage / "deploy" / f"增量说明-{version}.md",
        stage / "incremental" / archive.name,
        stage / "incremental" / f"{archive.name}.sha256",
    ]
    missing = [str(path) for path in required if not path.exists()]
    if missing:
        raise RuntimeError(f"增量包缺少文件: {missing}")
    forbidden = list(stage.rglob(".env"))
    if forbidden:
        raise RuntimeError(f"交付目录不得包含 .env: {forbidden}")


def verify_archive(archive: Path, version: str, payload_name: str) -> None:
    listing = rs.run("tar", "--zstd", "-tf", str(archive)).stdout.splitlines()
    bundle_dir = f"{APP}-{version}"
    prefix = f"{bundle_dir}/"
    for entry in listing:
        if entry != bundle_dir and not entry.startswith(prefix):
            raise RuntimeError(f"归档条目不在顶层目录内: {entry}")
        if entry.endswith("/.env") or entry == ".env":
            raise RuntimeError(f"归档不得包含 .env: {entry}")
        relative = entry[len(prefix):] if entry.startswith(prefix) else ""
        if relative == "data" or relative.startswith("data/"):
            raise RuntimeError(f"归档不得包含 data/: {entry}")
        if relative == "backups" or relative.startswith("backups/"):
            raise RuntimeError(f"归档不得包含 backups/: {entry}")
    required = {
        f"{prefix}deploy/bin/{APP}",
        f"{prefix}deploy/pip-mirror.service",
        f"{prefix}deploy/pip-mirror.toml",
        f"{prefix}deploy/.env.example",
        f"{prefix}deploy/部署说明-{version}.md",
        f"{prefix}deploy/增量说明-{version}.md",
        f"{prefix}deploy/source/src/main.rs",
        f"{prefix}incremental/{payload_name}",
        f"{prefix}incremental/{payload_name}.sha256",
    }
    if not required.issubset(set(listing)):
        missing = sorted(required - set(listing))
        raise RuntimeError(f"增量包缺少文件: {missing}")


def build(archive_path: Path, output: Path, target: str) -> Path:
    match = ARCHIVE_PATTERN.fullmatch(archive_path.name)
    if not match:
        raise RuntimeError(
            f"增量包文件名不符合 incremental_YYYYMMDD_HHMMSS.tar.zst: {archive_path.name}"
        )
    stamp = match.group(1)
    version = rs.app_version()
    binary = rs.verify_binary(target)

    output.mkdir(parents=True, exist_ok=True)
    bundle = output / f"{APP}-{version}-incremental-{stamp}.tar.zst"
    staging = Path(tempfile.mkdtemp(prefix=f".{APP}-incremental-", dir=output))
    try:
        stage = staging / f"{APP}-{version}"
        stage.mkdir()
        rs.install_program(stage, binary, version)

        note = render_note(archive_path, bundle, stamp)
        (stage / "deploy" / f"增量说明-{version}.md").write_text(note)

        payload_dir = stage / "incremental"
        payload_dir.mkdir()
        payload = payload_dir / archive_path.name
        shutil.copy2(archive_path, payload)
        digest = sha256(payload)
        (payload_dir / f"{archive_path.name}.sha256").write_text(
            f"{digest}  {archive_path.name}\n"
        )

        rs.verify_stage(stage, version)
        verify_stage(stage, version, archive_path)
        if bundle.exists():
            bundle.unlink()
        rs.make_archive(staging, version, bundle)
    finally:
        shutil.rmtree(staging, ignore_errors=True)

    verify_archive(bundle, version, archive_path.name)
    sha_path = rs.write_sha256(bundle)
    return bundle, sha_path


def main() -> None:
    parser = argparse.ArgumentParser(
        description="把增量载荷连同二进制与部署文件封装成单文件交付包"
    )
    parser.add_argument(
        "--archive",
        type=Path,
        help="增量载荷；默认取 incremental/ 下最新的 incremental_*.tar.zst",
    )
    parser.add_argument("--target", default="x86_64-unknown-linux-musl")
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    args = parser.parse_args()
    archive = args.archive or newest_archive()
    if not archive.is_file():
        raise RuntimeError(f"增量包不存在: {archive}")
    bundle, sha_path = build(archive, args.output, args.target)
    print(f"增量交付包: {bundle}")
    print(f"校验文件: {sha_path}")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"导出失败: {error}") from error
