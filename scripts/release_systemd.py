#!/usr/bin/env python3
"""制作 systemd 离线交付包；镜像数据已压缩，外层仅归档。"""

from __future__ import annotations

import argparse
from pathlib import Path
import shutil
import subprocess
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
APP = "pip-mirror"
DEPLOY_ROOT = Path("/var/lib/pip-mirror")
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


def verify_inputs(target: str, version: str) -> Path:
    binary = ROOT / "target" / target / "release" / APP
    for path in [binary, ROOT / "mirror.tar.zst", ROOT / "mirror.sha256", ROOT / "pip-mirror.lock"]:
        if not path.is_file():
            raise RuntimeError(f"缺少发布输入: {path}")
    run("sha256sum", "-c", "mirror.sha256")
    help_result = run(str(binary), "--help")
    if "serve" not in help_result.stdout:
        raise RuntimeError("发布二进制未通过 CLI 检查")
    binary_type = run("file", "-bL", str(binary)).stdout
    if "statically linked" not in binary_type and "static-pie linked" not in binary_type:
        raise RuntimeError(f"发布二进制不是静态链接: {binary_type.strip()}")
    with (ROOT / "pip-mirror.lock").open("rb") as handle:
        import json

        lock = json.load(handle)
    if lock.get("version") != 1 or not lock.get("files"):
        raise RuntimeError("pip-mirror.lock 为空或版本不受支持")
    verify_repository_files(lock["files"])
    print(f"解析清单: {len(lock['files'])} 个文件，仓库文件完整")
    return binary


def verify_repository_files(files: list[dict]) -> None:
    missing = []
    newest_mtime = 0.0
    for item in files:
        path = ROOT / "packages" / "simple" / item["package_name"] / item["filename"]
        if not path.is_file():
            missing.append(path)
            continue
        newest_mtime = max(newest_mtime, path.stat().st_mtime)
    if missing:
        examples = "\n".join(str(path) for path in missing[:5])
        raise RuntimeError(f"仓库缺少 {len(missing)} 个 lock 文件:\n{examples}")
    mirror_mtime = (ROOT / "mirror.tar.zst").stat().st_mtime
    if mirror_mtime < newest_mtime:
        raise RuntimeError("mirror.tar.zst 早于仓库文件，请先重新执行 sync-full --from-lock")


def copy_source(stage: Path) -> None:
    source = stage / "source"
    source.mkdir(parents=True)
    for name in SOURCE_FILES:
        shutil.copy2(ROOT / name, source / name)
    ignore = shutil.ignore_patterns("__pycache__", "*.pyc")
    for name in SOURCE_DIRS:
        shutil.copytree(ROOT / name, source / name, ignore=ignore)


def install_deploy_files(stage: Path, binary: Path, version: str) -> None:
    (stage / "bin").mkdir()
    shutil.copy2(binary, stage / "bin" / APP)
    shutil.copy2(ROOT / "pip-mirror.service", stage / "pip-mirror.service")
    shutil.copy2(ROOT / "mirror.tar.zst", stage / "mirror.tar.zst")
    shutil.copy2(ROOT / "mirror.sha256", stage / "mirror.sha256")
    for name in [".env.example", "pip-mirror.toml"]:
        shutil.copy2(ROOT / "deploy" / "systemd" / name, stage / name)
    template = (ROOT / "deploy" / "systemd" / "DEPLOYMENT.md").read_text()
    document = template.replace("__VERSION__", version)
    (stage / f"部署说明-{version}.md").write_text(document)
    copy_source(stage)


def verify_runtime_config(stage: Path) -> None:
    with (stage / "pip-mirror.toml").open("rb") as handle:
        config = tomllib.load(handle)
    if config["repository_dir"] != str(DEPLOY_ROOT / "data" / "packages"):
        raise RuntimeError("运行配置的数据目录不正确")
    for name in ["pip-mirror.toml", "pip-mirror.service", ".env.example"]:
        text = (stage / name).read_text()
        if "https://" in text:
            raise RuntimeError(f"运行配置含外部 HTTPS 地址: {name}")
    unit = (stage / "pip-mirror.service").read_text()
    if "ExecStart=" not in unit or " serve " not in unit or " sync" in unit:
        raise RuntimeError("systemd 启动命令不是本地 serve")
    if "User=pipmirror" not in unit or "EnvironmentFile=" not in unit:
        raise RuntimeError("systemd 用户或环境文件配置缺失")


def verify_archive(archive: Path, version: str) -> None:
    prefix = f"{APP}-{version}"
    required = {
        f"{prefix}/bin/pip-mirror",
        f"{prefix}/mirror.tar.zst",
        f"{prefix}/mirror.sha256",
        f"{prefix}/pip-mirror.service",
        f"{prefix}/.env.example",
        f"{prefix}/部署说明-{version}.md",
    }
    with tarfile.open(archive, "r:") as bundle:
        names = set(bundle.getnames())
    missing = required - names
    if missing:
        raise RuntimeError(f"交付包缺少文件: {sorted(missing)}")
    for name in names:
        parts = Path(name).parts
        if not parts or parts[0] != prefix:
            raise RuntimeError(f"交付包顶层目录不正确: {name}")
        if ".env" in parts or "data" in parts or "backups" in parts:
            raise RuntimeError(f"交付包不得包含 .env 或数据目录: {name}")


def main() -> None:
    parser = argparse.ArgumentParser(description="制作 pip-mirror systemd 离线交付包")
    parser.add_argument("--target", default="x86_64-unknown-linux-musl")
    args = parser.parse_args()
    version = app_version()
    binary = verify_inputs(args.target, version)

    dist = ROOT / "dist"
    stage = dist / f"{APP}-{version}"
    archive = dist / f"{APP}-{version}.tar"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    install_deploy_files(stage, binary, version)
    verify_runtime_config(stage)
    if archive.exists():
        archive.unlink()
    run("tar", "-cf", str(archive), "-C", str(dist), stage.name)
    verify_archive(archive, version)
    checksum = run("sha256sum", archive.name, cwd=dist).stdout
    archive.with_suffix(".tar.sha256").write_text(checksum)
    size_gib = archive.stat().st_size / (1024**3)
    print(f"交付包: {archive} ({size_gib:.2f} GiB，外层未压缩)")
    print(f"校验文件: {archive.with_suffix('.tar.sha256')}")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"发布失败: {error}") from error
