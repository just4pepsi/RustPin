# RustPin 跨平台改造待办清单

> 目标平台：**Windows + macOS** 同步推进（Linux / Wayland 后期通过 `rustpin-platform` 最小核心 Trait 接入）。
> UI 架构：**全部统一迁至 Slint**（复用常驻 Slint 线程），按平台条件编译依赖，确保单个平台构建/打包只包含本平台代码与依赖。

---

## 一、现状总览（按 Crate）

| Crate | 状态 | 说明 |
| --- | --- | --- |
| `rustpin-core` | ✅ 已跨平台 | 纯几何、颜色、像素缓冲与 PNG 编解码 |
| `rustpin-stitch` | ✅ 已跨平台 | 纯长截图拼接算法 |
| `rustpin-capture` | ✅ 基本就绪 | 已基于 `xcap = "0.9"`；待 macOS 实测权限引导与多屏缩放 |
| `rustpin-platform` | ✅ 架构就绪 | 核心 Trait + `windows/` + `macos/` + `stub.rs` 已拆分；待 macOS 实机/CI 联调 |
| `rustpin-ocr` | ✅ 依赖已解耦 | `windows` 仅 `cfg(windows)`；HTTP 已统一至 `ureq` (`native-tls`)；待 macOS Vision OCR 可选增强 |
| `rustpin-recorder` | ⚠️ 部分跨平台 | `GifRecorder` 纯 Rust 已跨平台；`mp4.rs`（MediaFoundation）/ `audio.rs`（WASAPI）仅 Windows |
| `rustpin-app` | ✅ 主循环已跨平台 | 全部业务窗口、主控制器与全部定时器已统一运行在进程主线程 Slint 事件循环；仅剩薄层 `win32_bridge`（`cfg(windows)`）；已接入 `macos-check` CI 与隐形 `TextInput` 中文 IME 候选框定位，待 macOS CI 实际验证 |

---

## 二、分阶段任务清单

### 阶段 1：构建解耦与基础服务抽象（✅ 已完成）
- [x] 将 `rustpin-ocr` 的 `windows` 依赖移至 `[target.'cfg(windows)'.dependencies]`，`windows_native.rs` / `mmmojo_ocr.rs` / `local_ocr.rs` 按平台条件编译
- [x] 抽象 `rustpin-platform` 公共接口为 Trait（`InstanceLock` / `HotKeyHandle` / `TrayHandle` / `ClipboardService` / `DialogService` / `DisplayService` / `WindowService` / `SystemService` / `Platform`）
- [x] 移除公共 API 中裸露的 Win32 `HWND`（改用平台无关 `WindowHandle`）与 `SnapWindow.hwnd`（改为 `SnapWindow.handle`）
- [x] 抽离纯跨平台快捷键解析模块 `hotkey_parse.rs`（支持 `Cmd`/`Command`/`Option`）
- [x] 统一数据目录、图片目录、深色主题检测、开机自启、文件管理器定位与原子写文件到 `SystemService`
- [x] 统一替换 `ai_ocr.rs`、`translate.rs`、`updater.rs` 的 WinHTTP 为 `ureq 3`（`native-tls`），移除 `winhttp.dll` 延迟加载
- [x] `updater.rs` 适配多平台资产命名、可执行文件魔数校验与替换脚本（Windows `.ps1` / macOS `.sh`）

### 阶段 2：桌面平台能力与 macOS 后端（✅ 骨架与核心完成，待 macOS CI/实机联调）
- [x] 新增跨平台双 `\0` 文件过滤器解析器 `rustpin-platform/src/filter.rs`
- [x] 新增 `MacosPlatform` 原生子模块（全部隔离在 `[target.'cfg(target_os = "macos")'.dependencies]` 下）：
  - [x] `instance.rs`：`flock` 单实例锁
  - [x] `clipboard.rs`：`arboard` 图片（BGRA ↔ RGBA）与文本读写
  - [x] `dialog.rs`：`rfd` 文件/目录/保存对话框
  - [x] `display.rs`：`xcap::Monitor` 显示器与缩放枚举
  - [x] `window.rs`：`xcap::Window` 可见顶层窗口枚举
  - [x] `hotkey.rs`：`global-hotkey` 全局快捷键注册与键码映射
  - [x] `tray.rs`：`tray-icon` 菜单栏托盘占位
- [x] 新增 `rustpin-app/src/app_events.rs`，将 `WM_HOTKEY`、`WM_COMMAND`、`WM_OPEN_UPDATE_SETTINGS` 统一收口为平台无关 `AppEvent`
- [x] `.github/workflows/ci.yml` `macos-check` job 已包含 `rustpin-app`（已静态排查并修复非 Windows 分支 `set_position` 类型错误与 `overlay_host` 缺失 `id` 绑定，待 GitHub Actions `macos-latest` 实际验证）
- [ ] macOS 实机/CI 联调：验证 `rfd` / `tray-icon` / `global-hotkey` 版本与编译，绑定 `muda::Menu` 常驻菜单与 `MenuEvent::receiver()`
- [ ] macOS 权限引导与提示（屏幕录制、辅助功能、本地通知）
- [x] 新增 `rustpin-app/src/controller_bus.rs`，将 11 条 `WM_USER` + `PostMessageW` 裸指针消息统一收敛为类型安全的 `ControllerMsg` 队列与可插拔唤醒器；移除 `pin.rs`、`record_ui/worker.rs`、`settings_ui/mod.rs`、`settings_ui/slint_bridge.rs`、`toast.rs` 中的控制器 `HWND`/`WM_USER` 依赖
- [x] 将 `main.rs` 主事件循环与全部 `SetTimer` 彻底迁出 Win32 隐藏窗口，与进程主线程 Slint 事件循环合二为一（`controller_bus` 唤醒器已统一至 `slint::invoke_from_event_loop`，`record_ui`/`stitch_ui`/`main.rs` 全部改用 `slint::Timer`，仅保留 `cfg(windows)` 极薄 `win32_bridge` 负责热键/托盘转发）；同时完成 F1 毫秒级响应优化（`OverlayWindow` 复用池 + 零拷贝 `SharedPixelBuffer` + 常驻/预热 `ParleyEngine` + `rustpin-core` `opt-level = 3` 像素热路径）

### 阶段 3：UI 与渲染层全面迁至 Slint（🚧 进行中）
- [x] 设置中心（`SettingsWindow`）
- [x] 顶部悬浮提示胶囊（`TopBanner`）
- [x] 录屏倒计时浮窗（`CountdownOverlay`，`countdown.rs`）
- [x] 右下角桌面通知卡片（`ToastCard`，`toast.rs`）
- [x] 截图历史记录窗口（`history_ui.rs`）
- [x] 截图翻译窗口（`translate_ui.rs`）
- [x] 录屏结果卡片（`record_result.rs`）
- [x] 桌面贴图窗口（`pin.rs`：无边框、置顶、缩放、透明度、鼠标穿透、双击标注）
- [x] 独立图片编辑器（`image_editor/*`：已迁至 Slint `ImageEditorWindow`，纯 BGRA 缓冲 + `parley + swash` `draw_runs_bgra`，彻底移除 Win32/GDI 依赖；已接入隐形定位 `TextInput` 支持中文 IME 候选框跟随光标）
- [~] 长截图控制条（`stitch_ui.rs`：控制条、方向弹层、侧边预览窗与 4 边 Slint 镂空选区框已完成；`DwmFlush` 已下沉至 `rustpin-platform::wait_compositor_frame()`，`HighResWaitTimer` / `PostMessageW` / `SendInput` 已 `cfg(windows)` 隔离并提供非 Windows 降级占位）
- [~] 录屏 HUD（`record_ui/*`：控制条、选项弹层、4 边 Slint 镂空选区框与透明 `HudOverlayWindow` 已完成；`LowLevelInputHook` 与 `GlobalEscGuard` 已 `cfg(windows)` 隔离并提供非 Windows 占位，待接入 macOS `CGEventTap` 与全局热键）
- [x] 截图全屏选区蒙层与标注工具栏（`overlay.rs`、`ui/overlay_window.slint`、`settings_ui/overlay_host.rs`：核心状态、增量脏区引擎与 `parley + swash` `draw_runs_bgra` 100% 跨平台共享；Windows 宿主在主线程同一 `winit` 消息循环中采用池化 GDI `CreateDIBSection` + 脏区 `BitBlt` 直接呈现，彻底规避全屏无边框 WGL OpenGL 触发显卡驱动 Exclusive Fullscreen / DirectFlip / G-Sync 切屏导致的 F1/Esc 黑屏，同时免去 `BGRA -> RGBA` 转码与每帧全屏纹理上传，配合后台线程异步释放重型帧缓冲与 60s 空闲 DIB 回收实现毫秒级零闪屏响应；macOS 等非 Windows 宿主使用池化 Slint `OverlayWindow` 并在原地刷新 `SharedPixelBuffer` 前先解除旧图引用避免每帧整屏克隆，已接入隐形定位 `TextInput` 支持中文 IME 候选框跟随光标）
- [~] 替换底层 Direct2D / DirectWrite / D3D11 SVG 渲染（`icons/svg.rs` 已全平台迁至 `resvg 0.49` 并移除 D3D11 依赖；`text_engine.rs` 已全平台复用 Slint 的 `parley 0.12 + swash 0.2`，`text.rs` 已彻底移除 `FontSet` 与 GDI 文本回退，仅保留 `cfg(windows)` `canvas/d2d.rs` 使用的 `with_canvas_d2d` / `create_canvas_text_layout`；`floating_ui.rs` 的 `HollowFrameWindow`、`monitor_work_area_for_rect`、`scale_factor_for_rect`、`compute_floating_bar_pos` 已全部跨平台化，Win32 专属辅助均已 `cfg(windows)` 隔离）

### 阶段 4：OCR、录屏与采集后端完善
- [~] `rustpin-ocr`：设置页已按平台标注 Windows 专属引擎与跨平台提示；待按需新增 macOS 原生 Vision Framework OCR（`VNRecognizeTextRequest`）
- [~] `rustpin-ocr`：`pp_ocr.rs` 已补齐 macOS `.app/Contents/Frameworks`、Homebrew（`/opt/homebrew/lib`、`/usr/local/lib`）与 Linux 运行库探测及跨平台错误提示（含单测），待 macOS 实机验证
- [ ] `rustpin-recorder`：非 Windows 平台 MP4 编码（AVFoundation / FFmpeg / 软编）与系统音频录制（ScreenCaptureKit / CoreAudio）
- [ ] `rustpin-capture`：实测 macOS 多屏 Retina 缩放、权限拒绝提示与 `draw_cursor` 行为

### 阶段 5：CI、打包与发布流程
- [ ] macOS 打包：`.icns`、`.app` Bundle、`.dmg`、`Info.plist` 权限说明、代码签名与公证
- [ ] `scripts/` 发布脚本与 `CHANGELOG` 同步支持多平台产物与校验文件
- [ ] 后期扩展 Linux（X11 优先，再评估 Wayland GlobalShortcuts Portal / 窗口吸附降级）

---

## 三、已确认架构决策
1. **平台优先级**：Windows + macOS 同步推进；Linux/Wayland 后期接入。
2. **UI 方案**：全部统一迁移至 Slint。
3. **依赖策略**：允许按需引入轻量成熟 crate，并通过 `target.'cfg(...)'` 严格隔离平台依赖。
4. **macOS 功能范围**：尽量与 Windows 同步推进。
