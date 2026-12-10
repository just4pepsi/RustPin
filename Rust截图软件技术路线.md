# Rust 桌面截图与贴图软件技术路线规划（对标 RustPin）

> **目标定位**：打造一款基于 Rust 的极致轻量、毫秒级唤醒、功能对标 PixPin 的现代桌面截图/贴图/标注/OCR/长截图/录屏工具。  
> **暂定推荐名称**：RustPin

## 二、核心技术栈选型（Rust 生态）

本方案**优先以 Windows 10/11 为首发主力平台**，并在架构层预留 macOS / Linux 跨平台抽象接口。

### 1. 窗口与系统底层（Platform HAL）
* **Windows 原生交互**：`windows`（微软官方 `windows-rs`）
  * 直接调用 Win32 窗口、DirectComposition（无闪烁透明合成）、DWM、UI Automation、IMM32（中文输入法）、剪贴板与系统托盘底层 API。
  * **为什么不强绑定 `winit` 做全部窗口？** 截图软件需要同时管理多块屏幕的独立无边框透明 Overlay、多个支持鼠标穿透/动态缩放/置顶的贴图窗口，以及精确的中文输入法候选框定位（`WM_IME_COMPOSITION`）。在 Windows 上直接封装一层精简的 `windows-rs` 窗口壳层，可控性远高于魔改 `winit`。
* **跨平台预留**：macOS 使用 `objc2` + `objc2-app-kit` + `ScreenCaptureKit`；Linux 使用 `smithay-client-toolkit`（Wayland）/ `x11rb`（X11）。
* **全局热键与托盘**：`global-hotkey`、`tray-icon`（或直接基于平台层封装以彻底解决热键冲突与托盘高 DPI 模糊）。

### 2. 2D 矢量与 GPU 渲染引擎
* **主力推荐**：**`skia-safe`**（Google Skia 的 Rust 绑定，配合 D3D12 / Vulkan / OpenGL 或 CPU 光栅化后端）
  * **优势**：工业级抗锯齿、阴影、高斯模糊、复杂路径、矢量箭头、高质量字体排版（结合 `skia-safe::textlayout`）一站式解决，渲染质感直接对标 Chrome / Flutter / PixPin。
* **轻量/纯 Rust 备选**：**`vello`**（GPU Compute Shader 矢量渲染，纯 Rust，性能极强但生态仍偏年轻）或 **`tiny-skia` + `cosmic-text`**（纯 CPU 渲染，无 C++ 编译依赖、极小体积，适合作为无 GPU 环境的降级方案）。
* **设置面板 UI**：
  * 截图工具栏、放大镜、标注画布、贴图窗口 → **100% Skia 自绘**（零启动延迟、极低内存）。
  * 复杂设置中心 / 历史记录面板 → 可选 **Slint**、**egui**，或按需拉起的独立轻量 WebView（关闭设置窗口即销毁进程，不常驻内存）。

### 3. 屏幕捕获后端（Capture）
* **Windows 首选**：**Windows.Graphics.Capture (WGC)**（可用 `windows-capture` 或基于 `windows-rs` 直接调用） + **DXGI Desktop Duplication**。
  * 相比传统 GDI `BitBlt`：GPU 零拷贝、毫秒级出帧、支持捕获硬件加速窗口与高刷屏、支持 HDR 画面采集。
  * **HDR 适配**：采集到 FP16 帧缓冲时，内置轻量 ACES/Reinhard Tone-Mapping 着色器将其正确映射为 SDR sRGB，避免 HDR 显示器截图过曝发白。
* **兜底方案**：GDI `BitBlt`（仅在旧系统或远程桌面无 DXGI 时降级使用）。

### 4. 窗口与 UI 控件自动探测
* **顶层窗口轮廓**：`EnumWindows` + `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`（精确剔除 Win10/11 隐形阴影边框）。
* **内部控件探测**：Windows **UI Automation (UIA)** 异步遍历可见控件树。
* **空间加速检索**：使用 **`rstar`**（Rust 高性能 R-Tree 空间索引）在截图唤醒瞬间建树，鼠标移动时 $O(\log N)$ 实时命中鼠标下的最小控件矩形，绝不阻塞渲染线程。

### 5. 离线 OCR 与视觉识别
* **推理引擎**：**`ort`**（ONNX Runtime 的高质量 Rust 绑定，支持 CPU / DirectML 加速）。
* **模型选型**：**PP-OCRv4（Mobile 轻量版）**（检测 `det` + 方向分类 `cls` + 识别 `rec`），中文准确率与速度表现极佳。
* **二维码/条形码识别**：**`rxing`** 或 **`rqrr`**（纯 Rust，极速离线解码）。
* **关键架构决策（独立 Worker 进程）**：OCR 模型加载后占用 150~300MB 内存，**绝不能常驻主进程**。必须编译为独立的 `pinix-ocr-worker` 可执行文件，主进程通过本地 IPC（Named Pipe + 共享内存传递图像帧）按需拉起；连续空闲 3~5 分钟无请求自动退出，确保平时常驻内存 **< 25MB**。

### 6. 长截图（滚动拼接）
* **图像处理**：`image`、`imageproc` + 手写 SIMD（`std::arch` / `wide`）加速关键比对循环。
* **核心算法**：动态 ROI 掩码剔除滚动条与固定吸顶/吸底栏 → 边缘梯度/行特征哈希粗定位偏移量 $dy$ → 归一化互相关（NCC）精校验 → 渐变羽化无缝拼接。

### 7. 录屏与动图管线
* **帧缓冲调度**：`crossbeam-channel` 或定长 **Ring Buffer** 实现采集线程与编码线程解耦（编码跟不上直接丢帧保流畅，不爆内存）。
* **GIF 编码**：**`gifski`**（Rust 原生库，跨帧调色盘优化，画质和压缩率业界顶尖）。
* **WebP 动图**：`webp-animation` / `libwebp-sys`。
* **MP4 视频编码**：优先调用系统硬件编码器（Windows **Media Foundation** H.264/HEVC，通过 `windows-rs` 零依赖调用，安装包不膨胀）；高级格式按需可选接入裁剪后的 FFmpeg。

### 8. 配置、持久化与日志
* **配置与序列化**：`serde` + `toml`（人类可读，方便同步/备份配置）。
* **截图历史与剪贴板记录**：`rusqlite`（SQLite WAL 模式，图片本体落盘存 WebP/PNG 缓存，数据库只存元数据与缩略图路径）。
* **日志与诊断**：`tracing` + `tracing-subscriber` + `tracing-appender`（按天滚动日志）。

---

## 三、Cargo Workspace 目录架构设计

建议采用多 Crate 的 Workspace 结构，彻底隔离平台代码、纯算法引擎与 UI 壳层，既加快增量编译，又方便单元测试：

```text
pinix/
├── Cargo.toml                      # Workspace 根配置与统一依赖版本
├── crates/
│   ├── pinix-core/                 # 基础数据结构：PhysicalRect/LogicalRect、颜色、错误类型、事件总线
│   ├── pinix-platform/             # OS 抽象层 (HAL)：多屏枚举、DPI 映射、原生窗口、热键、托盘、剪贴板、IME
│   ├── pinix-capture/              # 屏幕捕获：WGC / DXGI / GDI 降级、HDR Tone-Mapping、UIA 控件 R-Tree
│   ├── pinix-canvas/               # Skia 矢量标注引擎：图层场景图、工具状态机、马赛克/模糊滤镜、Undo/Redo
│   ├── pinix-pin/                  # 贴图管理器：置顶窗体、缩放/透明度/穿透/缩略图、隐形 OCR 选字层
│   ├── pinix-stitch/               # 长截图拼接引擎：滚动控制、动态掩码、特征粗匹配 + NCC 精拼接
│   ├── pinix-recorder/             # 区域录屏/动图管线：帧采集环形队列、gifski、MediaFoundation 硬编码
│   ├── pinix-ipc/                  # 主进程与 Worker 通信协议（Named Pipe + Shared Memory + bincode）
│   ├── pinix-ocr-worker/           # 【独立二进制】ONNX Runtime (ort) + PP-OCRv4 + 二维码解码，空闲自毁
│   └── pinix-app/                  # 【主程序二进制】应用生命周期、多屏 Overlay 协调、设置面板、资源打包
├── assets/
│   ├── icons/                      # 矢量 SVG 图标与托盘图标
│   └── models/                     # 可选内置或首次按需下载的 PP-OCRv4 ONNX 模型
└── scripts/
    └── build-installer.ps1         # WiX / NSIS 安装包打包与签名脚本
```

---

## 四、6 大关键技术难点与攻克方案

### 1. 多显示器 + 混合 DPI 完美适配
* **痛点**：主屏 150%、副屏 100% 时，创建横跨全虚拟桌面的单一大窗口会导致严重的 DPI 模糊、坐标漂移与窗口裁切。
* **解法**：
  1. 在程序 Manifest 中强制声明 **`PerMonitorV2`** DPI 感知。
  2. 每次按下截图热键，**为每块显示器独立创建一个物理尺寸完全贴合的全屏无边框 Overlay 窗口**。
  3. 业务逻辑统一在 **全局物理像素坐标系（`PhysicalRect`）** 中计算选区，各显示器窗口仅按自身偏移量与缩放比做视口裁剪绘制。

### 2. 毫秒级唤醒（零闪烁体感）
* **热路径优化**：
  * 按下热键 → 并行执行「DXGI/WGC 抓取当前帧」与「后台线程扫描窗口矩形」→ 拿到首帧立即将已预热的 Overlay 窗口置顶显示（目标 **< 30ms**）。
  * 内部 UIA 控件树异步加载，加载完成前先支持顶层窗口吸附，加载完毕平滑切换为精细控件吸附，绝不让用户等白屏。

### 3. 自绘标注画布的中文输入法（IME）跟随（Rust 桌面开发头号暗坑）
* 在 Skia 自绘文字标注工具时，必须让搜狗/微软拼音候选框精准贴在当前输入光标下方：
  * 在 Win32 窗口消息循环中截获 `WM_IME_STARTCOMPOSITION`、`WM_IME_COMPOSITION`、`WM_IME_ENDCOMPOSITION`。
  * 收到合成消息时，调用 `ImmGetContext` + `ImmSetCompositionWindow`（传入文字工具当前光标的屏幕客户区坐标），并调用 `ImmSetCandidateWindow` 定位候选词列表。
  * 在画布上实时渲染带下划线的预编辑字符串（Pre-edit / Composition String），确认上屏后通过 `WM_CHAR` 写入正式文本对象。

### 4. 无损马赛克、高斯模糊与可二次编辑标注
* 保留原始截屏纹理 `base_texture` 不动；
* 预先在后台或首次选用模糊/马赛克工具时生成一份对应的滤镜离线纹理 `blur_texture` / `mosaic_texture`；
* 用户涂抹或框选马赛克时，只记录矢量路径或矩形作为 **Clip Mask**，渲染时在该区域内采样滤镜纹理。这样实现 **120fps 流畅绘制 + 随时拖动/缩放/删除 + 无限 Undo/Redo**。

### 5. 贴图上的“网页级”划选复制文字
* 贴图窗口采用三层叠加架构：
  1. **底层**：高画质重采样底图（支持 Lanczos/Mipmap 缩放清晰不发虚）。
  2. **中层**：矢量标注层（允许直接在贴图上二次画框、打码）。
  3. **顶层（按需激活）**：调用 `pinix-ocr-worker` 返回每行/每字的归一化多边形坐标；鼠标在贴图上拖动时进行文本行命中测试，高亮半透明蓝底选区，`Ctrl+C` 即可直接复制纯文本。

### 6. 极致的常驻内存与体积控制
* **主进程目标**：托盘常驻内存 **15~25 MB**，CPU 0%。
* **OCR 隔离**：模型文件不随主程序启动加载，且推荐做成「首次点击 OCR 时按需下载模型包（约 15MB）」或独立离线包，保证主程序安装包控制在 **10~15 MB** 级别。
* **发布编译配置（`Cargo.toml`）**：
  ```toml
  [profile.release]
  opt-level = 3
  lto = "thin"
  codegen-units = 1
  strip = "symbols"
  panic = "abort"
  ```

---

## 五、分阶段开发路线图（Roadmap）

### Phase 1：最小闭环与基础设施（第 1~2 周）
* 搭建 Cargo Workspace、日志系统、单实例锁（防止多开）与系统托盘。
* 实现 Windows `PerMonitorV2` 多屏检测、DXGI/WGC 抓屏与 HDR Tone-Mapping。
* 实现全局热键唤起多屏独立 Overlay、鼠标拉框选区、放大镜实时取色（HEX/RGB）、复制到剪贴板与保存 PNG。
* **验收标准**：双屏混合 DPI 下截屏像素级对齐、无闪烁、热键唤醒延迟 < 50ms。

### Phase 2：智能吸附与矢量标注引擎（第 3~5 周）
* 接入 `DwmGetWindowAttribute` + UI Automation + `rstar` R-Tree，实现毫秒级窗口/控件高亮吸附。
* 基于 `skia-safe` 实现完整矢量画布：矩形、椭圆、箭头、直线、自由画笔、荧光笔、序号标号、马赛克/高斯模糊、文字工具（含完整 Win32 中文 IME 候选框跟随）。
* 实现图元选中、拖拽移动、控制点缩放、属性实时修改与 `Ctrl+Z / Ctrl+Y` 撤销重做栈。

### Phase 3：灵魂功能——贴图（Pin）系统（第 6~7 周）
* 实现独立贴图窗口管理器：截图直接贴图、剪贴板图片/纯文本/颜色值一键贴图。
* 支持滚轮缩放、Ctrl+滚轮调节透明度、鼠标穿透、旋转/镜像、双击折叠为缩略图、贴图历史回溯（误关恢复）。
* 复用 `pinix-canvas` 实现贴图上的二次标注与重新导出。

### Phase 4：离线 OCR 与视觉增强（第 8~10 周）
* 构建 `pinix-ocr-worker` 独立子进程与 `pinix-ipc` 共享内存通信协议。
* 集成 `ort` + PP-OCRv4 实现离线中英文识别与自动排版；集成 `rxing` 实现二维码自动识别。
* 实现贴图上的隐形文本选区层（直接划选复制贴图文字），并验证空闲自动退出释放内存机制。

### Phase 5：长截图与录屏/动图（第 11~14 周）
* 实现 `pinix-stitch`：选区锁定、自动模拟滚轮/手动滚动采集、静态边栏掩码过滤、实时预览与无缝长图导出。
* 实现 `pinix-recorder`：区域录屏框、高帧率 WGC 流式采集环形缓冲、集成 `gifski` 导出高画质 GIF、集成 Media Foundation 硬件编码导出 MP4、可选录制鼠标点击/按键提示。

### Phase 6：工程打磨与发布准备（第 15~16 周）
* 实现设置中心（快捷键自定义、命名规则、自动保存、代理/模型管理、开机自启）与 SQLite 历史回溯面板。
* 引入 `sccache` + GitHub Actions 自动构建 CI/CD、制作安装包（MSI/NSIS）与便携绿色版、配置增量自动更新。
* （后续拓展）基于 `pinix-platform` 抽象层逐步适配 macOS (`ScreenCaptureKit` + `objc2`) 与 Linux (Wayland)。

---

## 六、前期避坑清单（重点关注）

1. **`skia-safe` 编译耗时**：优先使用官方提供的预编译二进制特性（确保本地网络或镜像能拉取 `skia-binaries`），避免每次全量从源码编译 Skia C++。
2. **杀毒软件误报**：Rust 编写的全局热键 + 屏幕抓取 + 模拟滚轮（长截图）程序极易触发 Windows Defender / 360 误报，正式发布前务必规划 EV/OV 代码签名证书（或开源社区可申请 SignPath 免费签名）。
3. **剪贴板格式兼容**：写入剪贴板时同时提供 `CF_DIBV5`（兼容老软件与透明通道）、`PNG` 自定义格式（兼容微信/QQ/浏览器/Office 保留透明背景），以及按需提供文件列表 `CF_HDROP`。
4. **焦点管理**：截图 Overlay 与贴图窗口弹出时需妥善处理 `WS_EX_NOACTIVATE`（不抢占原窗口焦点），避免用户想截取下拉菜单或悬浮弹窗时，一按热键菜单就消失。
