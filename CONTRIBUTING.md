# RustPin 贡献指南

感谢参与 **RustPin** 开发！提交 Pull Request 前请了解以下约定。

---

## 一、分支约定

- **`dev`**：默认集成分支，**所有开发与外部 PR 请统一提向 `dev`**。
- **`main`**：稳定发布分支，禁止直接提交或强推，仅接受 PR 合并进入。
- 推荐工作分支命名：`fix/<主题>`、`feat/<主题>`、`perf/<主题>`、`refactor/<主题>`、`docs/<主题>`。

---

## 二、本地环境与自动格式化

### 环境要求

- Windows 10 / 11（x64）
- [Rust 工具链](https://rustup.rs/)（`x86_64-pc-windows-msvc`，含 `rustfmt`、`clippy`）
- Visual Studio 2022 或 Build Tools（勾选 **使用 C++ 的桌面开发**）
- （推荐）安装 VS Code **Slint** 扩展或 `cargo install slint-lsp`，用于格式化 `.slint` 文件

### 启用 Git Hooks（克隆后执行一次）

```powershell
git config core.hooksPath .githooks
```

启用后自动生效：
- **`pre-commit`**：禁止在 `main` 分支直接提交（允许 merge 冲突解决后的合并提交），并自动格式化已暂存的 `*.rs` 与 `*.slint` 文件。
- **`pre-push`**：拦截直接推送或删除远程 `main` 分支。

---

## 三、提交流程与 PR 要求

1. Fork 本仓库，基于最新 `dev` 创建独立工作分支：
   ```bash
   git fetch upstream dev
   git checkout -b fix/your-topic upstream/dev
   ```
2. 完成修改后，在本地跑通与 CI 一致的三道校验：
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
3. 向 **`dev`** 分支发起 PR，按模板填写改动说明、关联 Issue（`Closes #编号` / `Fixes #编号`）及验证结果；未运行的检查需注明原因。
4. 涉及 UI、多屏、DPI、HDR、录屏或热键时，请附上 Windows 真机实测说明或截图/GIF；**AI 辅助生成的 PR 须先以 Draft 发起，经人工审核后再转为 Ready**。

---

## 四、Commit 与 PR 标题规范

统一使用 **中文类型前缀 + 简明摘要**（禁止 `feat:`、`fix:`、`chore:` 等英文前缀），推荐中文冒号 `：` 分隔，末尾不加句号：

```text
<类型>：<中文简明摘要>
```

| 类型 | 适用场景 |
| :--- | :--- |
| `新增` | 新功能、新标注工具、新设置项 |
| `修复` | Bug 修复、崩溃/泄漏/边界条件修正 |
| `优化` | 性能、内存、体积或交互体验优化 |
| `重构` | 代码结构重构与模块拆分（不改变外部行为） |
| `样式` | 仅代码格式调整或纯视觉微调 |
| `文档` | README、文档、注释更新 |
| `测试` | 新增或修复单元测试 |
| `流水线` | GitHub Actions、CNB 与发布流水线变更 |
| `构建` | Cargo 依赖、编译选项、打包脚本调整 |
| `发布` | 发版升版本号、更新日志 |

Issue 关联脚注（写于 Commit 正文末尾）：
- `Closes #<编号>` / `Fixes #<编号>`：合入后自动关闭 Issue
- `Refs #<编号>`：仅关联参考，不自动关闭

---

## 五、代码红线

- **分层边界**：`rustpin-core` 禁止引入 Win32 依赖；保持 7 个 crate 单向依赖，不跨层耦合。
- **轻量约束**：禁止随意引入重型第三方 crate（如 `serde`、`reqwest`、`tokio`、`clap`），确需新增须在 PR 中说明体积影响。
- **代码风格**：遵守根目录 [`rustfmt.toml`](rustfmt.toml)（Edition 2021、`max_width = 100`、4 空格、LF）；按关注点拆分模块。
- **Windows 安全**：`unsafe` 保持最小作用域，系统句柄使用 RAII `Drop` 管理；耗时操作放后台线程；外部命令附加 `CREATE_NO_WINDOW`（`0x0800_0000`）；持有 `RefCell` 借用期间禁止调用可能触发嵌套消息循环的 API。
