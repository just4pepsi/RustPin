---
name: rustpin-coding
description: >-
  Guides writing, refactoring, and verifying Rust and Slint code in the RustPin workspace.
  Use when adding features, fixing bugs, refactoring modules, or editing Rust/Slint source files under crates/.
---

# RustPin 代码编写规范

在 RustPin 仓库中编写、重构或审查 Rust 与 Slint 代码时，必须遵循以下架构约束、目录分类、单文件拆分标准、编码约定与验证流程。

## 1. Workspace 分层与依赖红线

严格维护 7 个 crate 的单向依赖边界，不跨层耦合：

- `crates/rustpin-core`：纯几何、颜色、像素缓冲与基础类型；**禁止引入 Win32 依赖**。
- `crates/rustpin-platform`：跨平台系统集成（托盘、全局热键、剪贴板、单实例锁、内存修剪、自启、文件对话框）。
- `crates/rustpin-capture`：DXGI / GDI 截屏与 DWM / UIA 窗口探测。
- `crates/rustpin-ocr`：多引擎 OCR（本地直连 / Windows 原生 / PaddleOCR / 多协议 AI 视觉）、二维码与多协议翻译抽象。
- `crates/rustpin-stitch`：长截图拼接算法。
- `crates/rustpin-recorder`：原生 MP4 / GIF 录屏编码与音频采集。
- `crates/rustpin-app`：主事件循环、Slint 声明式 UI、D2D/软渲染画布与标注、配置持久化、外观主题与在线更新。

### 跨平台抽象与分阶段实现策略

- **先抽象层、后平台实现**：涉及系统能力（窗口、托盘、热键、剪贴板、截屏、OCR、录屏、IME、文件对话框等）的新功能或重构时，先在门面或 trait 层定义清晰的跨平台抽象接口，业务与状态机逻辑尽量保持零 Win32 依赖。
- **当前优先实现 Windows**：现阶段**先落地并维护 Windows 平台实现**（通过 `#[cfg(target_os = "windows")]` 挂载到 `win/` 或 `platform/windows/`）；**macOS 与 Linux 实现暂不实现**，仅在必要位置保留最小占位/空实现或返回不支持错误（避免强行编写未经实机验证的跨平台半成品代码）。

### 轻量单文件与体积约束

- Release 构建开启 `opt-level = "z"`、`lto = "fat"`、`strip = "symbols"`、`panic = "abort"`，并通过 `/DELAYLOAD` 延迟加载重型系统 DLL（`d2d1`/`dxgi`/`dwrite`/`mfplat` 等），配合精简内嵌资源控制便携单文件体积（当前含 Slint 渲染引擎与界面资源约 ~9 MB 级）。
- **禁止随意引入重型第三方 crate**（如 `serde`、`reqwest`、`tokio`、`clap` 等）。优先复用标准库、`windows` crate、`slint` 及项目已有轻量模块（如 `config/` 手写 TOML、`updater/` 手写 JSON 解析、`sha256.rs` 零依赖哈希）。新增依赖前必须评估对二进制体积与编译时间的影响。

## 2. 目录分层与单文件拆分规范

### 单文件行数红线

- **目标体积**：常规源文件（`.rs` / `.slint`）保持在 **200–500 行**，职责单一、边界清晰。
- **拆分阈值**：单个文件接近或超过 **700–800 行** 时，必须按职责拆分为同名目录与子模块，禁止继续堆叠上千行巨型文件。
- **测试分离**：单元测试较多（如 >150 行）时，从主逻辑文件中抽离到同目录 `tests.rs`（`#[cfg(test)] mod tests;`），保持主模块易读。

### 文件夹分层原则

- **按能力域收敛（横向归类）**：同一能力域下的多个引擎、后端或同类模块必须归入统一父目录，禁止在同级平铺多个带相同功能前缀/后缀的文件或目录（例如将多个 OCR 实现统一收进 `ocr/`，而非同级平铺 `ai_ocr/` + `mmmojo_ocr_win/`）。
- **按职责逐层拆分（纵向分层）**：复杂模块内部按「门面/协调（`mod.rs`）→ 数据与状态模型 → 交互/回调 → 渲染/宿主 → 平台实现」分层，将纯业务逻辑与 UI / Win32 胶水代码解耦。
- **门面与平台实现合一**：跨平台门面与特定 OS 原生实现放入同一功能目录（如 `mod.rs` + `win/`），通过 `#[cfg(...)] mod win;` 挂载，避免使用 `#[path = "..."]` 跨目录拼接。
- **Slint UI 按窗口层级与复用粒度分层**：以单一编译入口与全局主题为根，向下分为「独立顶层窗口（`windows/`，文件名带 `window` 表示跨平台独立窗口而非 Windows 专属）」「无边框悬浮浮层（`floating/`）」「功能分页（`pages/`，复杂分页再拆子目录）」「跨窗口复用组件（`components/`）」。
- **命名去冗余与深度控制**：文件或子目录归入明确父目录后，移除已在父目录体现的重复词缀（如 `ocr/ai/` 而非 `ocr/ai_ocr/`、`callbacks/appearance.rs` 而非 `callbacks/cb_appearance.rs`、`hosts/pin.rs` 而非 `hosts/pin_host.rs`）；有效目录深度保持在 **2–4 层**，单个独立文件不强行套一层仅含 `mod.rs` 的空目录。

## 3. 格式与注释规范

- 严格遵守根目录 `rustfmt.toml`（Edition 2021、`max_width = 100`、4 空格缩进、Unix LF、自动重排 imports 与 modules）。
- **中文注释**：
  - 模块顶层使用 `//!` 说明职责定位，公开函数/结构体及非显而易见的内部算法使用 `///` 编写简洁中文文档注释。
  - 行内注释重点解释 **“为什么这样做”**（如 Win32 坑点、防重入、并发/生命周期顺序、性能权衡），不写复述语法的废话注释。

## 4. Windows 原生与性能安全规范

- **`unsafe` 最小化与 RAII**：所有 Win32 `unsafe` 作用域尽量收窄；系统句柄、GDI/D2D 对象、WinHTTP 会话等资源用带 `Drop` 的包装类型管理（参考 `WinHttpHandle`、`SingleInstance`），注意结构体字段声明顺序即释放顺序。
- **防重入与线程通信**：
  - 持有 `thread_local! RefCell` 状态借用时，禁止触发可能引发嵌套消息循环的 Win32 API（如模态文件对话框、弹窗）；需先释放借用再执行。
  - 耗时操作（网络请求、OCR、大文件下载）放在后台线程，通过消息通道/`PostMessageW` 回传主线程或 Slint 事件循环更新 UI。
- **静默子进程**：调用外部命令行（如 `reg`、`cmd` 等）必须附加 `.creation_flags(0x0800_0000)`（`CREATE_NO_WINDOW`），避免弹出控制台黑框。
- **网络与代理**：使用 WinHTTP 时优先 `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`（失败再回退 `WINHTTP_ACCESS_TYPE_DEFAULT_PROXY`），并设置合理超时与响应体上限。
- **性能与内存**：
  - 高频绘制/交互路径避免每帧重复大块堆分配，沿用脏区增量渲染思路。
  - 瞬态窗口关闭后调用 `crate::memory::reclaim_after_transient_close()` 控制常驻内存基线。
  - `tracing` 在 Release 构建启用 `release_max_level_warn`，关键错误使用 `warn!` / `error!`。
- **可测试性**：将解析、计算、状态机等纯逻辑从 Win32 调用中剥离出来，并补充对应 `#[cfg(test)]` 单元测试。

## 5. 变更后强制验证

每次代码修改完成后，按与 `.github/workflows/ci.yml` 一致的标准执行全量校验：

1. 格式检查：`cargo fmt --all -- --check`（如需自动格式化先运行 `cargo fmt --all`）
2. 静态检查：`cargo clippy --workspace --all-targets -- -D warnings`
3. 单元测试：`cargo test --workspace`

**临时测试代码清理**：用于复现问题或临时验证的测试代码，测试完成后必须删除；只有长期保留的回归测试才可进入仓库。

> 若终端提示 `linker 'link.exe' not found`，先通过 VS 2022 `vcvars64.bat` 初始化 MSVC 环境后再执行上述命令；离线环境可追加 `--offline`。
