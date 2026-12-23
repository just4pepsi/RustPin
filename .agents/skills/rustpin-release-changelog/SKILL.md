---
name: rustpin-release-changelog
description: >-
  Generates structured per-version changelogs, GitHub/CNB release notes, and
  guides the RustPin version release workflow. Use when preparing a release,
  bumping workspace version, updating CHANGELOG.md, or summarizing changes
  between Git tags.
---

# RustPin 版本发布与更新日志规范

在准备新版本发布、生成 `CHANGELOG.md` 或撰写 GitHub / CNB Release Notes 时，严格按本流程执行。模板见 [changelog-template.md](./references/changelog-template.md)。

## 1. 版本号与标签规则

- 采用语义化版本号 `MAJOR.MINOR.PATCH`：
  - `MAJOR`：破坏性架构调整或配置格式不兼容变更。
  - `MINOR`：新增核心功能或重要模块升级（如新工具、热更新、新录屏模式）。
  - `PATCH`：Bug 修复、交互细节与性能微调。
  - 预发布版本使用 `-rc.N` / `-beta.N` 后缀（`scripts/publish_cnb_release.ps1` 会自动将含 `-` 的标签标记为 prerelease）。
- 版本号**单一事实源**在根目录 `Cargo.toml` 的 `[workspace.package].version`，7 个子 crate 通过 `version.workspace = true` 自动继承；升级版本后运行一次 `cargo check` 或 `cargo test` 同步刷新 `Cargo.lock`。
- **Git 标签与发布通道规则**：
  - **`dev` 滚动预览包（Pre-release）**：每次推送 `dev` 分支自动触发构建与双端预发布（固定滚动标签 `dev`，`prerelease: true` + `make_latest: false`），产物命名为 `rustpin-dev.exe`、`rustpin-dev.exe.sha256`、`RustPin-dev-windows-x64.zip`。**不会**影响正式版用户的 `/releases/latest` 自动更新检查。
  - **版本化预发布包（Pre-release）**：推送 `vX.Y.Z-dev.N` / `vX.Y.Z-beta.N` / `vX.Y.Z-rc.N` 标签触发预发布（同样标记 `prerelease: true` + `make_latest: false`），产物使用 `rustpin-dev.exe` 命名以防覆盖正式版。
  - **正式版（Latest Release）**：推送 `vX.Y.Z` 标签触发正式发布（`prerelease: false` + `make_latest: true`），产物为 `rustpin.exe`、`rustpin.exe.sha256`、`RustPin-windows-x64.zip`。

## 2. 收集版本变更

生成更新日志前，必须从真实 Git 历史提取区间提交，不可凭记忆编造：

1. 查看已有标签：`git tag --sort=-v:refname`
2. 获取上一版本至当前的提交列表：
   `git log <prev_tag>..HEAD --oneline --no-merges`
3. 查看改动范围以确认重点模块：
   `git diff --stat <prev_tag>..HEAD`
4. **提炼与去噪原则**：
   - 将针对同一功能的多次零碎提交合并为 1 条面向用户的完整描述。
   - 过滤纯格式化、拼写修正、内部中间回退等对用户无感知的噪声提交。
   - 面向用户表达“带来了什么新能力 / 解决了什么问题”，**加粗功能关键词开头**，避免直接贴内部函数名或原始 commit 哈希。

## 3. 更新日志标准结构

统一适用于 `CHANGELOG.md`、GitHub Release Notes 与 CNB Release 正文（完整示例见 [changelog-template.md](./references/changelog-template.md)）：

- **版本标题**：`## [vX.Y.Z] - YYYY-MM-DD — <一句版本核心主题>`
- **标准分组**（按以下顺序排列，**仅保留有实际条目的分组，不留空标题**）：
  1. `### ✨ 新增功能`
  2. `### 🚀 优化与性能`
  3. `### 🐛 问题修复`
  4. `### ⚠️ 升级与兼容提示`（仅在配置字段变化、依赖变化或需手动覆盖升级时输出）
  5. `### 🔧 工程与构建`（仅在 CI/打包/分发渠道调整时简述）
- **下载与校验说明**：每版 Release Notes 末尾附上双渠道下载与完整性校验说明：
  - CNB 国内高速源：`https://cnb.cool/rustpin.cnb/RustPin/-/releases/tag/vX.Y.Z`
  - GitHub Releases：`https://github.com/just4pepsi/RustPin/releases/tag/vX.Y.Z`
  - 产物清单：`rustpin.exe`（Windows x64 单文件便携版）与 `rustpin.exe.sha256`（SHA-256 校验文件）

## 4. Dev 发包流程（滚动预览包与版本化预发布）

RustPin 区分 **dev 预览通道**与 **release 正式通道**，两者产物命名、标签与 GitHub Actions Artifact 均完全隔离：

| 通道 | 触发方式 | 标签 | 产物文件名 | Actions Artifact | 是否推送正式版自动更新 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **dev 滚动预览** | `git push origin dev` | `dev`（自动强推更新） | `rustpin-dev.exe` / `.sha256` / `RustPin-dev-windows-x64.zip` | `rustpin-dev-windows-x64` | 否（`prerelease: true`、`make_latest: false`） |
| **版本化预发布** | `git push origin vX.Y.Z-rc.1`（或 `-beta.N` / `-dev.N`） | `vX.Y.Z-*` | `rustpin-dev.exe` / `.sha256` / `RustPin-dev-windows-x64.zip` | `rustpin-dev-windows-x64` | 否（`prerelease: true`、`make_latest: false`） |
| **release 正式版** | 合入 `main` 并 `git push origin vX.Y.Z` | `vX.Y.Z` | `rustpin.exe` / `.sha256` / `RustPin-windows-x64.zip` | `rustpin-release-windows-x64` | 是（`prerelease: false`、`make_latest: true`） |

### 云端 Dev 发包
1. 确认工作区干净且本地 `cargo fmt`、`cargo clippy`、`cargo test` 通过。
2. 推送至 `dev` 分支：`git push origin dev`。
3. 等待 GitHub Actions 中 `windows-build` 自动完成：
   - 生成并上传 Artifact `rustpin-dev-windows-x64`；
   - 自动更新滚动标签 `dev` 并发布 **GitHub Pre-release**（`.../releases/tag/dev`）；
   - 自动同步 `dev` 分支与 `dev` 标签至 CNB，并发布 **CNB Pre-release**（配置 `CNB_TOKEN` 时生效）。
4. 若需保留固定测试快照，可打版本化预发布标签：`git tag -a vX.Y.Z-dev.1 -m "RustPin vX.Y.Z-dev.1"` 并 `git push origin vX.Y.Z-dev.1`。

### 本地打包命令
```powershell
# 本地打包 dev 预览包（输出 dist/rustpin-dev.exe、.sha256、RustPin-dev-windows-x64.zip）
.\scripts\package.ps1 -Channel dev

# 本地打包 release 正式包（输出 dist/rustpin.exe、.sha256、RustPin-windows-x64.zip）
.\scripts\package.ps1 -Channel release

# 本地已跑完校验后快速重新打包（仅限本地调试）
.\scripts\package.ps1 -Channel dev -SkipChecks
```

## 5. 正式发版检查清单（`dev` → `release/*` → `main` → 回流 `dev`）

执行发版时按顺序逐项确认：

1. **从 `dev` 创建发版分支**：
   `git checkout dev`、`git pull origin dev`，再切出 `git checkout -b release/vX.Y.Z`。
2. **更新版本号与文档**：
   - 修改根 `Cargo.toml` 的 `[workspace.package].version` 并同步 `Cargo.lock`。
   - 更新 `CHANGELOG.md`（若项目维护该文件），并核对 `README.md` 中的版本或新功能说明。
3. **全量验证通过**：工作区干净，且 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全部通过。
4. **提交发版 Commit 并推送发版分支**：
   - 使用 `chore(release): 发布 RustPin vX.Y.Z <核心主题>` 提交，并推送 `git push -u origin release/vX.Y.Z`。
5. **合入 `main` 并打附注标签触发双发**：
   - 将 `release/vX.Y.Z` 合入 `main`（可通过向 `main` 提 PR 过门禁，或本地 `git merge --no-ff release/vX.Y.Z`）：
   - 在 `main` 上创建附注标签（Annotated Tag）：`git tag -a vX.Y.Z -m "RustPin vX.Y.Z: <摘要>"`
   - 推送触发云端构建与双发：`git push origin main` 与 `git push origin vX.Y.Z`
6. **发布后核验**：确认 GitHub Actions 中 `Publish GitHub Release`、`Sync Git branch/tag to CNB`、`Publish CNB Release` 均成功，且两端均包含 `rustpin.exe` 与 `rustpin.exe.sha256`。
7. **将 `main` 回流至 `dev`（发版后必做）**：
   `git checkout dev` → `git pull origin dev` → `git merge main` → `git push origin dev`，确保下一轮开发基于已发布代码线继续推进。
