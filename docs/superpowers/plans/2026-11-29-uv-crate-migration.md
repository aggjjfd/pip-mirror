# 迁移到 uv 官方 crate：aarch64 target + PEP 508 marker

## 背景

当前 `pip-mirror` 需要支持 linux aarch64 作为解析目标，同时希望顶层 `packages` 条目支持 PEP 508 环境标记（marker）写法。调研发现 aarch64 被两处手写逻辑硬编码拒绝，且顶层包引用解析是手写的子集实现。

## 现状（已核实）

| 能力 | 现状 | 代码位置 |
|---|---|---|
| PEP 440 版本 | 已用 `pep440_rs 0.7.3`（uv 维护并发布） | `Cargo.toml` |
| PEP 508 requirement/marker | 已用 `pep508_rs 0.9.2`，但仅用于 `requires_dist` | `src/resolver/markers.rs` |
| 顶层 `packages` 解析 | **手写**：`包名[extras]版本约束` 子集 | `src/filters.rs:388` |
| wheel 文件名解析 | **手写** PEP 427 拆分 | `src/wheel_url.rs:135` |
| 平台标签匹配 | **手写** 白名单 + 拒绝子串 | `src/filters.rs:76-109` |
| Python/ABI 标签匹配 | **手写** | `src/filters/wheel_abi.rs` |
| 架构映射 | **手写**，仅 linux x86_64 / win x86 / win AMD64 | `src/resolver/types.rs:178` |

aarch64 被挡住的三个点：
1. `src/filters.rs:10` `REJECTED_SUBSTRINGS` 直接包含 `"aarch64"`、`"arm64"`。
2. `src/resolver/types.rs:178` `map_platform` 不认 aarch64，返回 `None` 后被 `from_specs` 静默丢弃。
3. `src/filters.rs:87` `is_accepted_wheel_impl` 白名单只有 `linux_x86_64`。

## 目标 crate（均已发布 crates.io，0.0.102）

| crate | 用途 | 替换对象 |
|---|---|---|
| `uv-platform-tags` | 平台标签、兼容性判断、交叉目标 | `filters.rs` 标签匹配、`wheel_abi.rs` |
| `uv-distribution-filename` | wheel 文件名解析 | `wheel_url.rs` 的 `parse_wheel_filename` |
| `uv-pep508` | requirement + marker | `filters.rs` 的 `parse_package_ref`、`markers.rs` |
| `uv-pep440` | 版本、版本约束 | `pep440_rs`（24 个文件） |
| `uv-normalize` | 包名归一化 | `normalize_package_name` |

## 已验证的关键事实

- 9 个平台兼容性场景实测通过（aarch64 命中、x86 wheel 对 aarch64 拒绝、glibc 上限拒绝、musllinux 拒绝、纯 Python wheel 通配）。
- `Tags::from_env` 的 `TagsOptions { manylinux_compatible: true, is_cross: true }` 是交叉解析必需；`default()` 会滤掉 manylinux。
- `Requirement.marker` 在新版是 `MarkerTree`（`TRUE` 表示无条件），不是 `Option`。
- `astral-pubgrub 0.3.3` 依赖 `astral-version-ranges`，**不绑定** pep440，可保留。
- uv 自身用 `astral-pubgrub 0.7.1` + `version-ranges 0.2.3`，但那是可选升级，不是本任务必需。
- rustc 已升到 1.100.1；uv crate 要求 ≥1.98。

## 分阶段实施

### 阶段 1：平台标签（解决 aarch64，风险最低）

1. `Cargo.toml` 增加 `uv-platform-tags = "0.0.102"`。
2. `src/resolver/types.rs`：
   - `map_platform` 增加 `"aarch64" | "arm64"` → `("linux", "Linux", "aarch64", "posix")`。
   - `SUPPORTED_RESOLUTION_TARGETS` 增加 aarch64 组合（3.8–3.12）。
3. `src/filters.rs`：用 `PlatformTag` / 兼容标签集合替换 `REJECTED_SUBSTRINGS` + `is_accepted_wheel_impl` + `tag_matches_target`。
4. `src/filters/wheel_abi.rs`：用 `LanguageTag` / `AbiTag` 替换手写 ABI 匹配。
5. 保留 `is_accepted_wheel` 等公开签名，内部换实现，减少调用方改动。

### 阶段 2：wheel 文件名解析

1. `Cargo.toml` 增加 `uv-distribution-filename`（会引入 `uv-pep440`）。
2. `src/wheel_url.rs` 用 `WheelFilename::from_str` 替换手写解析。
3. **此时出现版本类型分叉**：`WheelFilename.version` 是 `uv_pep440::Version`，项目其他地方仍是 `pep440_rs::Version`。
   - 短期：在边界处用字符串桥接（`.to_string()` 再 `parse`）。
   - 长期：见阶段 3。

### 阶段 3：统一版本类型（可选，改动最大）

1. `Cargo.toml` 用 `uv-pep440` 替换 `pep440_rs`。
2. 24 个文件将 `pep440_rs::` 改为 `uv_pep440::`（机械替换，API 基本一致）。
3. `parse_package_ref` 改用 `uv_pep508`，顶层包引用直接支持 marker。
4. 顶层 `packages` 条目带 marker 时，按 target 逐个求值，决定该条目对哪些目标生效。

## 阶段 3 的语义设计（顶层 marker）

`packages` 条目从 `String` 改为可携带 marker 的规格：

```toml
packages = [
    "numpy",
    "pywin32; sys_platform == 'win32'",
    "onnxruntime-gpu; platform_machine == 'x86_64'",
]
```

行为：某条目在某个 target 下 marker 求值为 false 时，该条目对这个 target 不参与解析；若对所有 target 都为 false，则该条目被整体忽略并给出提示（而不是静默丢弃），便于排查。

## 不做的事

- 不升级 `astral-pubgrub`（0.3.3 足够，升级牵涉 `Ranges` API 重写）。
- 不引入 musllinux 支持（除非明确需要；多数包无 musllinux wheel）。
- 不引入 macosx / windows-arm 等未要求的目标。

## 验证策略

1. 单元测试：`tests/filters_tests.rs` 增加 aarch64 正反例。
2. 集成测试：`tests/resolver_tests.rs` 增加 aarch64 target 的解析用例。
3. 实机验证：`sync --dry-run` 指向 aarch64 target，确认计划中有 aarch64 wheel。
4. 回归：全量 `cargo test`，确认现有 x86_64/win 行为不变。

## 附录：包索引 404 的语义对齐 uv

上游元数据里出现不存在的包名（如 `notifiers 1.3.1` 把 `requests` 写成 `requestes`）
曾让整次解析以 `Metadata(Http { status: 404 })` 中止，已解析成功的包也拿不到。

uv 的做法是不把 404 当作致命错误：

- `crates/uv-client` 把索引 404 映射为 `ErrorKind::RemotePackageNotFound`；
- `crates/uv-resolver/src/resolver/provider.rs` 将其转为 `VersionsResponse::NotFound`（`Ok` 而非 `Err`）；
- `crates/uv-resolver/src/resolver/mod.rs` 记为 `UnavailablePackage::NotFound` 并返回空候选，
  由 PubGrub 正常回溯其它版本。

本项目在 `src/resolver/metadata.rs` 的 `fetch_package_index` 采用同样语义：404 返回空
`PackageIndex`，让该依赖解不可用、求解器继续回溯。其它 HTTP 错误仍照常上报。

回归测试见 `tests/resolver_regression_tests.rs`：
`test_package_index_404_yields_empty_versions` 与
`test_missing_dependency_package_falls_back_to_other_version`。

