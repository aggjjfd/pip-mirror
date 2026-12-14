#!/usr/bin/env python3
"""把增量载荷封装成符合离线交付规范的单文件导出包。"""

from __future__ import annotations

import argparse
import hashlib
import re
import shutil
import subprocess
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
APP = "pip-mirror"
INCREMENTAL_DIR = ROOT / "incremental"
NOTE_TEMPLATE = ROOT / "deploy" / "systemd" / "INCREMENTAL.md"
ARCHIVE_PATTERN = re.compile(r"incremental_(\d{8}_\d{6})\.tar\.zst")


def app_version() -> str:
    with (ROOT / "Cargo.toml").open("rb") as handle:
        return tomllib.load(handle)["package"]["version"]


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


def render_note(
    archive: Path,
    bundle: Path,
    bundle_dir: str,
    stamp: str,
) -> str:
    template = NOTE_TEMPLATE.read_text()
    return (
        template.replace("__VERSION__", app_version())
        .replace("__ARCHIVE__", archive.name)
        .replace("__BUNDLE__", bundle.name)
        .replace("__BUNDLE_DIR__", bundle_dir)
        .replace("__STAMP__", stamp)
    )


def make_archive(stage: Path, output: Path) -> Path:
    archive = output / f"{stage.name}.tar.zst"
    if archive.exists():
        archive.unlink()
    subprocess.run(
        [
            "tar",
            "-C",
            str(output),
            "--zstd",
            "-cf",
            str(archive),
            stage.name,
        ],
        check=True,
    )
    return archive


def verify_archive(
    archive: Path,
    bundle_dir: str,
    payload_name: str,
    note_name: str,
) -> None:
    listing = subprocess.run(
        ["tar", "-tf", str(archive)],
        check=True,
        text=True,
        capture_output=True,
    ).stdout.splitlines()
    prefix = f"{bundle_dir}/"
    for entry in listing:
        if entry != bundle_dir and not entry.startswith(prefix):
            raise RuntimeError(f"归档条目不在顶层目录内: {entry}")
        if entry.endswith("/.env") or entry == ".env":
            raise RuntimeError(f"归档不得包含 .env: {entry}")
        if entry == bundle_dir or entry == prefix:
            continue
        relative = entry[len(prefix):]
        if relative == "data" or relative.startswith("data/"):
            raise RuntimeError(f"归档不得包含 data/: {entry}")
        if relative == "backups" or relative.startswith("backups/"):
            raise RuntimeError(f"归档不得包含 backups/: {entry}")
    required = {
        f"{prefix}{payload_name}",
        f"{prefix}{payload_name}.sha256",
        f"{prefix}{note_name}",
    }
    if not required.issubset(set(listing)):
        raise RuntimeError("导出包缺少增量载荷、校验文件或部署说明")


def build(archive_path: Path, output: Path) -> Path:
    match = ARCHIVE_PATTERN.fullmatch(archive_path.name)
    if not match:
        raise RuntimeError(
            f"增量包文件名不符合 incremental_YYYYMMDD_HHMMSS.tar.zst: {archive_path.name}"
        )
    stamp = match.group(1)
    version = app_version()
    output.mkdir(parents=True, exist_ok=True)
    bundle_dir = f"{APP}-{version}-incremental-{stamp}"
    stage = output / bundle_dir
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)

    payload = stage / archive_path.name
    shutil.copy2(archive_path, payload)
    digest = sha256(payload)
    (stage / f"{archive_path.name}.sha256").write_text(
        f"{digest}  {archive_path.name}\n"
    )

    bundle = output / f"{bundle_dir}.tar.zst"
    note_name = f"增量说明-{version}.md"
    note = render_note(archive_path, bundle, bundle_dir, stamp)
    (stage / note_name).write_text(note)

    bundle = make_archive(stage, output)
    shutil.rmtree(stage)
    verify_archive(bundle, bundle_dir, archive_path.name, note_name)
    (output / f"{bundle.name}.sha256").write_text(
        f"{sha256(bundle)}  {bundle.name}\n"
    )
    return bundle


def main() -> None:
    parser = argparse.ArgumentParser(
        description="把增量载荷封装成单文件离线导出包"
    )
    parser.add_argument(
        "--archive",
        type=Path,
        help="增量载荷；默认取 incremental/ 下最新的 incremental_*.tar.zst",
    )
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    args = parser.parse_args()
    archive = args.archive or newest_archive()
    if not archive.is_file():
        raise RuntimeError(f"增量包不存在: {archive}")
    bundle = build(archive, args.output)
    print(f"增量导出包: {bundle}")
    print(f"校验文件: {bundle}.sha256")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"导出失败: {error}") from error
