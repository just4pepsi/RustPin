# RustPin 技术架构与分阶段开发路线图

> **项目定位**：一款基于 Rust 打造的极致轻量、毫秒级唤醒、单文件绿色便携（Release ~**1.2 MB**）的现代 Windows 桌面截图、矢量标注、贴图、OCR 翻译、长截图与区域录屏工具。  
> **当前进度**：**Phase 1 ~ Phase 5 核心功能已全部落地并通过单元测试，即将进入 Phase 6（工程打磨与生态完善）**。

---

## 一、核心技术栈选型与落地实践

本方案**以 Windows 10/11 为首发主力平台**，通过多 Crate Workspace 彻底隔离纯算法层、系统平台层与 UI 交互层，并在架构上预留跨平台拓展空间。

### 1. 窗口与系统底层（`rustpin-platform`）
* **Windows 原生交互**：直接基于微软官方 `windows`（`windows-rs`）封装精简 HAL，不强绑定重型 GUI 框架：
  * 精确控制多块显示器的独立无边框物理像素 1:1 Overlay、置顶贴图窗口、镂空鼠标穿透采集框与分层透明弹窗（`WS_EX_LAYERED` + `UpdateLayeredWindow`）。
  * 完整接入 Win32 `IMM32`（`WM_IME_STARTCOMPOSITION` + `ImmSetCompositionWindow`），实现画布文字输入时中文输入法候选框精准跟随。
  * 原生支持 Win11 DWM 抗锯齿圆角与投影（`DWMWA_WINDOW_CORNER_PREFERENCE` / `DWMWA_BORDER_COLOR`），并在旧版系统自动回退区域裁剪。
  * 内置单实例互斥锁、全局热键冲突自动回退（`F1` → `Ctrl+1` → `Alt+A`）、全局临时 `Esc` 退出守卫、系统托盘（加载内嵌 `.ico` 图标）、`CF_DIBV5 + PNG` 双格式剪贴板与系统保存对话框。

### 2. 轻量自绘渲染引擎与公共悬浮 UI（`rustpin-app`）
* **设计取舍**：未引入动辄数十 MB 且编译耗时的 C++ 外部图形库，而是基于**纯 Rust 抗锯齿 SDF（有符号距离场）光栅化 + 缓存背景整行 `memcpy` + 原生 GDI ClearType 文本合成**：
  * 预计算每块显示器的原图与压暗底图缓存，拖拽框选保持高刷流畅度，彻底消除掉帧与闪烁。
  * 统一主题配置（`theme.rs`）：全局色板、字号、工具栏尺寸、1.24× 图标缩放倍率、提示气泡与指向箭头弹窗参数单点维护，主截图栏、长截图栏与录屏栏样式完全同步。
  * 公共悬浮组件（`floating_ui.rs`）：抽取统一工具栏底板/按钮/分隔线、按键提示气泡（`FloatingTooltip`）、带一体化 SDF 指向箭头与柔和投影的分层下拉菜单（`render_popover_menu_layered`）、镂空穿透边框（`HollowFrameWindow`）与全局 `Esc` 守卫（`GlobalEscGuard`）。

### 3. 屏幕捕获后端（`rustpin-capture`）
* **主通道**：**DXGI Desktop Duplication**（支持硬件加速窗口与高刷屏；采集到 HDR FP16 帧时自动执行 ACES 色调映射转换为 sRGB，避免过曝发白）。
* **可靠兜底**：首帧未就绪、静止桌面超时或受限会话下自动无缝回退至 **GDI `BitBlt`**，根治偶发黑屏问题。

### 4. 窗口与 UI 控件自动探测
* **顶层窗口轮廓**：`EnumWindows` + `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` 精确剔除隐形阴影边框。
* **最小 UI 单元吸附**：唤起截图后立即支持顶层窗口吸附，同时在后台线程异步遍历可见窗口的 **UI Automation (UIA)** 控件树，完成后无阻塞刷新至最精细的子控件区域。
* **交互控制**：支持悬停状态下**鼠标滚轮**在父/子控件层级间切换、**`Tab` 键**在「窗口内元素」与「仅顶层窗口」模式间切换。

### 5. 可扩展多引擎 OCR 与翻译（`rustpin-ocr`）
* **统一抽象接口**：定义 `OcrProvider` Trait 与 `OcrManager` 调度器，支持运行时切换引擎，零侵入扩展：
  * **Local OCR（默认）**：可指向本地轻量 OCR 服务/客户端组件，不增加主程序发布体积。
  * **Windows Native OCR**：直接复用系统内置 OCR 能力，零体积增量。
  * **PP-OCR**：预留 ONNX Runtime / 独立 Worker 进程离线推理实现（空闲自毁，确保主进程常驻低内存）。
  * **AI OCR**：支持接入多模态视觉大模型接口完成复杂排版识别。
* **翻译交互**：工具栏按钮与快捷键 `T` 一键触发「识别 → 翻译 → 可复制译文浮窗（`translate_ui.rs`）」。

### 6. 长截图滚动拼接（`rustpin-stitch`）
* **零依赖纯 Rust 纵向拼接引擎**：
  * 自动裁剪右侧滚动条并动态识别/剥离固定吸顶头栏与吸底尾栏，避免重影。
  * 引入**零偏移基线校验（`zero_shift_score`）**：候选纵向偏移必须显著优于 `dy == 0` 基线才允许拼接延伸，彻底避免页面触底、静止画面或光标闪烁导致的误扩展。
  * 接缝处执行 4 行渐变羽化融合，并提供零拷贝缩略图降采样渲染。
* **无干扰采集交互（`stitch_ui.rs`）**：通过 `WindowFromPoint` + `PostMessageW(WM_MOUSEWHEEL)` 实现无光标闪动的平滑自动向下滚动，搭配无边框实时缩略图（蓝框总览 + 绿框当前视口）与自定义悬浮操作栏。

### 7. 区域录屏与动图管线（`rustpin-recorder`）
* **零依赖 GIF89a 编码器**：采集时直接将 BGRA 帧实时量化为 256 色索引帧并设置帧上限防内存膨胀，结束时通过内置 LZW 压缩输出标准循环 GIF89a。
* **交互体验（`record_ui.rs`）**：提供带抗锯齿指向箭头的**录制延迟**（`无延迟 / -1s ~ -10s`）与**录制帧率**（`15 / 24 / 30 / 60FPS`）悬浮下拉弹窗、暂停/继续、红/蓝状态边框与一键导出至图片目录。

---

## 二、当前 Cargo Workspace 目录架构

```text
RustPin/
├── Cargo.toml                      # Workspace 根配置与 Release LTO/Strip 优化
├── rustfmt.toml                    # 统一代码格式化配置
├── README.md                       # 使用说明、快捷键与本地构建文档
├── Rust截图软件技术路线.md            # 本文档
├── assets/
│   ├── app.manifest                # PerMonitorV2 DPI 感知清单
│   ├── app.rc                      # Windows 资源嵌入脚本
│   └── icon.ico / icon.png / .svg  # 应用与系统托盘图标
└── crates/
    ├── rustpin-core/               # 物理像素几何、色彩与 HDR ACES 色调映射、帧缓冲与 PNG 编码
    ├── rustpin-platform/           # OS HAL：DPI、单实例锁、多屏枚举、DWM+UIA 控件探测、热键、托盘、剪贴板、保存
    ├── rustpin-capture/            # 屏幕捕获：DXGI Desktop Duplication + GDI 无缝兜底
    ├── rustpin-ocr/                # 多引擎 OCR 抽象（Local / Windows Native / PP-OCR / AI）与翻译接口
    ├── rustpin-stitch/             # 长截图纵向拼接引擎（动态掩码、零偏移校验、羽化融合、缩略图渲染）
    ├── rustpin-recorder/           # 零依赖区域 GIF 录屏引擎（256 色量化 + LZW GIF89a）
    └── rustpin-app/                # 【主程序二进制】
        ├── build.rs                # 嵌入应用图标与 DPI 清单
        └── src/
            ├── main.rs             # 应用入口、消息循环与各子模式调度
            ├── theme.rs            # 全局统一主题色板、字号与工具栏/弹窗规范
            ├── floating_ui.rs      # 公共悬浮组件：工具栏壳层、提示气泡、带箭头分层弹窗、镂空框、全局 Esc 守卫
            ├── overlay.rs          # 多屏独立 1:1 Overlay 窗口与键鼠/IME 事件分发
            ├── session.rs          # 截图、吸附、标注工具栏与二级样式条纯状态机
            ├── canvas.rs           # 矢量标注画布（图形/虚线圆角/箭头/画笔/文字/序号/马赛克/橡皮擦）
            ├── render.rs           # 缓存底图合成、放大镜、自动避让全局快捷键卡、工具栏与画布控点绘制
            ├── text.rs             # 原生 GDI ClearType 字体集与对齐排版
            ├── pin.rs              # 置顶桌面贴图窗口（缩放、透明度、双击关闭、复制保存）
            ├── translate_ui.rs     # OCR 识别与翻译结果浮窗
            ├── stitch_ui.rs        # 长截图悬浮栏、自动滚动与无边框缩略图窗口
            └── record_ui.rs        # 区域录屏悬浮栏、延迟/帧率指向弹窗与定时采集
```

---

## 三、关键技术难点与落地解法

1. **多显示器 + 混合 DPI 精准对齐**
   * 强制声明 `PerMonitorV2`，为每块显示器独立创建物理像素 1:1 贴合的 Overlay 窗口；全部交互在全局物理坐标系（`PhysicalRect`）下计算，按各自显示器偏移与 DPI 缩放绘制。
2. **零闪烁与高刷流畅度**
   * 唤醒时预构建单屏原图与压暗图缓存，重绘退化为整行 `memcpy` + 局部 SDF 矢量叠加；分层弹窗采用 `UpdateLayeredWindow` + Alpha 平面恢复技术，实现 ClearType 锐利文字与抗锯齿投影/箭头共存。
3. **画布中文输入法（IME）跟随**
   * 截获 `WM_IME_STARTCOMPOSITION`，调用 `ImmGetContext` + `ImmSetCompositionWindow` 将候选框精准定位到文字标注光标下方。
4. **长截图无干扰滚动与防误扩**
   * 放弃会引起鼠标指针闪动的 `SetCursorPos + SendInput`，改用 `WindowFromPoint + PostMessageW(WM_MOUSEWHEEL)`；叠加 `zero_shift_score` 零偏移基线校验，确保触底与局部光标闪烁不再误拼接。
5. **全局焦点安全与体积控制**
   * 悬浮栏与弹窗使用 `WS_EX_NOACTIVATE` 防止抢占目标窗口焦点，同时配合临时全局 `RegisterHotKey(VK_ESCAPE)` 与轮询兜底，保证任意焦点下按 `Esc` 均可立即退出。
   * Release 启用 `opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`，单文件绿色版稳定控制在 **~1.2 MB**。

---

## 四、分阶段开发路线图（Roadmap）

### Phase 1：最小闭环与基础设施 — **已完成 ✅**
- [x] 搭建 Cargo Workspace、日志系统（`tracing`）、单实例锁与系统托盘（含内嵌应用图标）。
- [x] 实现 `PerMonitorV2` 多屏检测、DXGI Desktop Duplication（含 HDR ACES 色调映射）与 GDI 兜底抓屏。
- [x] 实现全局热键唤起多屏 Overlay、框选/移动/8 向缩放、11×11 放大镜实时取色（HEX/RGB）、`CF_DIBV5 + PNG` 剪贴板写入与 PNG 保存。

### Phase 2：智能吸附与矢量标注引擎 — **已完成 ✅**
- [x] 实现 `DwmGetWindowAttribute` 顶层窗口轮廓 + 后台异步 UIA 控件树最小单元吸附，支持滚轮切换父/子层级与 `Tab` 切换窗口/元素模式。
- [x] 实现完整矢量画布：矩形/圆角矩形（含虚线圆角）、椭圆、填充、5 种线型、7 种箭头、画笔、文字（含 Win32 中文 IME 候选框跟随）、5 种序号格式、马赛克/高斯模糊、橡皮擦与撤销/重做栈。
- [x] 实现主工具栏、动态二级样式条、悬浮滑块与一键圆角预设、画布内 8 点缩放控点与实时圆角拖拽控点，以及左下角自动避让全局快捷键提示卡。

### Phase 3：桌面贴图（Pin）系统 — **已完成 ✅**
- [x] 实现独立置顶贴图窗口管理器：支持从截图/长截图一键贴图，多张贴图同时置顶互不干扰。
- [x] 支持左键拖动、滚轮缩放（20%–500%）、`Ctrl+滚轮` 调节透明度、双击快速关闭、`Ctrl+C` 复制与 `Ctrl+S` 保存。
- [ ] *后续增强*：剪贴板纯文本/色值一键贴图、鼠标穿透模式、贴图二次标注与误关历史恢复。

### Phase 4：多引擎 OCR 与截图翻译 — **已完成核心闭环 ✅**
- [x] 构建 `rustpin-ocr` 统一 `OcrProvider` 抽象与调度器，内置 Local OCR、Windows 原生 OCR、PP-OCR、AI OCR 四种引擎架构。
- [x] 打通主工具栏/快捷键 `T` 截图识别与翻译流程，提供可复制译文浮窗（`translate_ui.rs`）。
- [ ] *后续增强*：独立 `rustpin-ocr-worker` 进程按需加载 PP-OCRv4 模型并空闲自毁、二维码自动识别、贴图隐形划选文字层。

### Phase 5：长截图与区域录屏 — **已完成核心闭环 ✅**
- [x] 实现 `rustpin-stitch` 纵向滚动拼接引擎与 `stitch_ui.rs`（镂空穿透采集框、无光标闪动自动滚动、固定头尾/滚动条排除、零偏移防误扩、无边框缩略图与一键复制/保存/贴图）。
- [x] 实现 `rustpin-recorder` 零依赖 GIF89a 录屏引擎与 `record_ui.rs`（带指向箭头的延迟/帧率选择弹窗、暂停/继续、一键导出 GIF）。
- [x] 抽离全局统一主题配置（`theme.rs`）与公共悬浮组件库（`floating_ui.rs`），统一全应用工具栏与弹窗视觉规范。
- [ ] *后续增强*：集成 Windows Media Foundation 硬件编码导出 MP4、可选录制鼠标点击/按键高亮提示。

### Phase 6：工程打磨与发布生态 — **规划中 🚧**
- [ ] **设置中心与配置持久化**：基于 `serde + toml` 管理自定义快捷键、默认保存目录/命名规则、OCR/翻译引擎配置、开机自启与代理设置。
- [ ] **截图历史与回溯面板**：引入轻量本地索引（SQLite WAL + 图片缓存），支持历史记录检索、重新贴图与复用历史截图区域。
- [ ] **工程化与 CI/CD**：接入 GitHub Actions 自动测试、Clippy 门禁、Release 便携版与 MSI/NSIS 安装包自动发布，规划代码签名以降低杀毒软件误报。
- [ ] **跨平台预留拓展**：基于 `rustpin-platform` 抽象层探索 macOS（`ScreenCaptureKit`）与 Linux（Wayland/X11）支持。

---

## 五、工程质量与避坑备忘

1. **零警告质量门禁**：提交前统一执行 `cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings` 与 `cargo test --workspace`。
2. **剪贴板双格式兼容**：写入剪贴板同时提供 `CF_DIBV5`（兼容传统软件）与 `PNG` 自定义格式（兼容现代办公与即时通讯软件保留清晰度与透明通道）。
3. **焦点保护**：所有悬浮工具栏与弹层必须携带 `WS_EX_NOACTIVATE`，避免唤起截图或操作菜单时导致目标程序的下拉菜单/浮层消失。
4. **杀毒软件误报预防**：涉及全局热键、屏幕采集与滚动消息转发，正式分发版本建议通过代码签名证书（或开源签名计划）签名发布。
