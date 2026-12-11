<div align="center">

<img src="assets/icon.png" alt="RustPin Logo" width="88" />

# RustPin

**极致轻量、毫秒级唤醒的 Windows 桌面截图、矢量标注、贴图、多引擎 OCR 翻译、长截图与区域录屏工具**

[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D6.svg?logo=windows)](https://github.com/just4pepsi/RustPin)
[![Portable](https://img.shields.io/badge/Release-~1.2%20MB%20单文件绿色版-2589FF.svg)](https://github.com/just4pepsi/RustPin/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](https://opensource.org/licenses/MIT)

</div>

---

## 为什么选择 RustPin？

- **极致轻量，单文件绿色便携**：基于 Rust 与 Windows 原生系统接口（Win32 / DXGI / UIA / Media Foundation / WASAPI / WinHTTP）深度构建，不依赖 Electron、Qt、FFmpeg 或任何外部 DLL，Release 编译产物仅约 **1.2 MB**，双击即用、卸载零残留。
- **毫秒级唤醒与零闪烁高刷交互**：预计算单屏原图/压暗底图缓存 + 纯 Rust 抗锯齿 SDF 矢量渲染 + 原生 GDI ClearType 排版，在多显示器、高刷屏与混合 DPI 环境下依然丝滑跟手。
- **全能高效的一体化屏幕工作流**：从智能 UI 吸附截图、画布矢量二次编辑、桌面置顶贴图与二次标注、多引擎离线/AI OCR 翻译、自动滚动长截图，到原生 H.264 MP4（含音频与键鼠波纹提示）区域录屏，一套轻量工具全部搞定。
- **隐私可控、完全开源**：MIT 协议开源，配置文件以纯文本 TOML 落盘于 `%APPDATA%\RustPin\config.toml`，无广告、无后台遥测、无强制登录。

---

## 核心功能详解

### 1. 高精度多屏截图与智能 UI 吸附
- **混合 DPI 物理像素 1:1 对齐**：内嵌 `PerMonitorV2` 清单，为每块显示器独立创建物理像素贴合的全屏 Overlay，跨屏拖拽无模糊、无坐标错位。
- **DXGI + HDR 抓屏管线**：优先使用 DXGI Desktop Duplication，自动对 HDR FP16 帧执行 ACES 色调映射防止过曝发白；在受限桌面或静止帧场景自动无缝回退至 GDI `BitBlt`，杜绝黑屏。
- **最小 UI 单元智能吸附**：结合 DWM 窗口轮廓与后台异步 UI Automation（UIA）控件树自动吸附网页侧栏、按钮、正文卡片等最小单元；悬停时支持 **滚轮切换父/子层级**、`Tab` 切换「元素 / 顶层窗口」模式。
- **屏幕像素标尺 & 十字测距（`M`）**：按 `M` 键一键开关像素标尺——未框选时呈现全屏十字准星与屏幕刻度，框选后沿选区上/左边缘标出 10px / 50px / 100px 精准像素刻度，便于前端/设计对齐量距。
- **11×11 放大镜取色与颜色历史板**：实时预览像素网格并支持 `Shift` 切换 `HEX / RGB`、`C` 一键复制色值；自动持久化最近 **10 个取色记录**，可从**托盘「最近取色」子菜单**或**设置中心颜色历史板**随时一键复用。
- **上次选区复现与快捷键提示卡**：按 `R` 恢复上次截图选区、`Shift+R` 立即重复复制上次选区、`, / .` 打开历史中心；左下角自动避让深色快捷键引导卡在光标或选区靠近时自动移位。

### 2. 矢量标注与画布直接编辑
- **丰富标注工具集**：支持矩形/圆角矩形、椭圆（描边/填充）、5 种线型（实线/虚线/点线等）、7 种箭头样式、自由画笔、文字输入（完整接入 Win32 `IMM32`，中文输入法候选框精准跟随光标）、5 种序号格式（`1/①/a/A/I`）、马赛克/高斯模糊与橡皮擦，支持 `Ctrl+Z / Ctrl+Y` 多步撤销重做。
- **画布内直接编辑**：绘制图形后自动呈现 **8 向缩放控点**与**画布内圆角拖拽控点**，可直接移动、缩放并实时将直角拉满为胶囊形；工具栏内置圆角一键预设（`直角 / 8 / 24 / 胶囊`）与悬浮滑块，鼠标滚轮即可平滑调节粗细、字号、序号与圆角大小。

### 3. 桌面贴图（Pin）工作流
- **多源一键贴图**：截图选区按 **`F2`**、长截图一键贴图、历史中心重新贴图，或使用全局快捷键 **`F3`** 将剪贴板中的**图片、纯文本（自动生成卡片）或 HEX 色值（自动生成色卡）**直接贴在屏幕最顶层。
- **贴图交互与右键完整菜单**：
  - 左键拖动、滚轮缩放（20%–500%）、`Ctrl+滚轮` 调透明度、**双击或 `Esc` 快速关闭**、`Ctrl+C` 复制、`Ctrl+S` 保存。
  - **编辑标注（`E`）**：贴图后发现漏画箭头或马赛克？右键「编辑标注」直接复用全套矢量画布二次编辑，按 `F2` 原位替换更新贴图。
  - **识别文字 / 翻译（`T`）**：直接对任意桌面贴图发起 OCR 识别与按需翻译。
  - **图像变换与窗口控制**：顺/逆时针 90° 旋转（`R` / `Shift+R`）、水平/垂直镜像（`H` / `V`）、还原 100% 与不透明（`0`）、窗口置顶开关（蓝边置顶 / 灰边普通）、折叠为缩略图、鼠标穿透模式（托盘一键恢复）以及误关历史恢复。
  - **全局一键隐身**：全局快捷键 **`Shift+F3`** 或托盘菜单一键隐藏/恢复当前所有桌面贴图，临时演示或录屏时瞬间清场。

### 4. 可扩展多引擎 OCR 与按需翻译
- **四大可切换引擎**（通过统一 `OcrEngine` Trait 抽象，支持失败自动回退 Windows 原生 OCR）：
  1. **本地 OCR（默认）**：内置 MMMojo FFI 原生直连与最小化 Protobuf 编解码，支持一键自动扫描填充本机 OCR 组件与运行库路径，亦兼容外部桥接程序，不增加主程序体积。
  2. **Windows 原生 OCR**：直接调用 Windows 10/11 系统内置离线语言包，零配置开箱即用。
  3. **PP-OCR 离线引擎**：支持配置外部 Worker 进程与本地模型目录离线推理，避免主进程常驻高内存。
  4. **AI 多模态 OCR & 翻译**：支持 **OpenAI 兼容（`/chat/completions`）**、**Ollama 原生（`/api/chat`）**、**Anthropic（`/v1/messages`）** 三种标准协议，地址、模型、API Key 全部由用户自主配置（本地 Ollama / `localhost` 无需 API Key），并内置「测试 AI 连接」一键握手诊断。
- **无闪烁对比窗与按需翻译**：按 `T` 弹出左图右文对比窗，支持原生鼠标划选/全选复制；**默认仅展示识别原文（不自动发起翻译）**，需要时点击底部「显示译文」或「译文覆盖」再按需触发翻译。

### 5. 滚动长截图
- 镂空鼠标穿透置顶采集框，支持**无光标闪动自动向下滚动**（`WM_MOUSEWHEEL` 定向投递）与手动滚动双模式。
- 纯 Rust 纵向拼接引擎自动剔除右侧滚动条及固定吸顶/吸底栏，引入零偏移基线校验杜绝页面触底误扩展，接缝处执行 4 行渐变羽化融合。
- 无边框实时缩略图预览（蓝框总览 + 绿框当前视口），完成后一键复制、保存或贴图。

### 6. 区域录屏（原生 MP4 H.264 + 音频 + GIF + 键鼠提示）
- **双格式流式导出**：
  - **MP4 (H.264 + AAC)**：调用 Windows 原生 Media Foundation（`IMFSinkWriter` + NV12 色彩转换）流式直写磁盘，无需 FFmpeg、画质清晰、长录不爆内存。
  - **GIF 动图**：零外部依赖实时 256 色量化 + LZW GIF89a 循环动图编码。
- **多音源自由选择（WASAPI）**：MP4 模式下支持在工具栏一键切换 **不录制声音 / 系统声音（Loopback）/ 麦克风 / 系统 + 麦克风双轨混音**，暂停/继续录制时音画同步。
- **键盘按键气泡 & 鼠标点击波纹**：工具栏一键开关，录制时自动在画面中叠加左/右键点击扩散波纹（蓝/橙区分）与底部居中键盘按键气泡（零全局键盘钩子，不触发杀软误报）。
- **便捷悬浮控制**：带抗锯齿指向箭头的录制延迟（`无延迟 / -1s ~ -10s`）与帧率（`15 / 24 / 30 / 60FPS`）选择弹窗。

### 7. 设置中心、截图历史与轻量自更新
- **统一主题自绘设置中心**：支持原生行内输入框（完整支持鼠标拖选、双击选词、`Ctrl+A/C/V/X` 与中文 IME）、**全局快捷键点击录制并即时热更新**、默认保存路径/前缀、自动保存、开机自启、OCR 引擎检测与 AI 测试。
- **缩略图截图历史中心**：自动归档历史截图并按设定条数上限清理，支持网格缩略图浏览、一键重新贴图、复制、另存与删除。
- **轻量自更新检查**：设置中心「关于」页内置基于原生 WinHTTP 的 GitHub Releases 版本检查与一键跳转下载。

---

## 快捷键速查表

| 场景 | 快捷键 | 功能 |
| --- | --- | --- |
| **全局** | `F1`（可在设置中心自定义） | 唤起截图（也可双击托盘图标） |
| **全局** | `F3`（可在设置中心自定义） | 剪贴板图片 / 文本 / HEX 色值一键贴图 |
| **全局** | `Shift+F3`（可在设置中心自定义） | 一键隐藏 / 显示全部桌面贴图 |
| **截图选区** | `Enter` / `Ctrl+C` / 双击选区 | 复制选区图片到剪贴板（`CF_DIBV5 + PNG` 双格式） |
| **截图选区** | **`F2`** | 将选区贴图到桌面置顶显示 |
| **截图选区** | `Ctrl+S` | 另存为 PNG 文件 |
| **截图选区** | `T` | 对选区执行 OCR 文字识别（可按需翻译） |
| **截图选区** | `L` / `G` | 启动滚动长截图 / 启动区域录屏（MP4 / GIF） |
| **截图选区** | `R` / `Shift+R` | 恢复上次截图选区 / 立即重复复制上次选区 |
| **截图选区** | `,` / `.` | 打开截图历史中心 |
| **截图选区** | `M` | 开关屏幕像素标尺与全屏十字测距线 |
| **截图选区** | `Ctrl+A` | 全选整个虚拟桌面 |
| **吸附与取色** | `鼠标滚轮` / `Tab`（未框选时） | 切换父/子 UI 元素层级 / 切换「元素 / 仅窗口」吸附 |
| **吸附与取色** | `Shift` / `C` | 切换 `HEX / RGB` 色值格式 / 复制色值（自动记入 10 色历史板） |
| **精准微调** | `W / A / S / D` | 1px 逐像素移动鼠标光标 |
| **精准微调** | `方向键` / `Shift+方向键` / `Ctrl+方向键` | 1px 移动选区 / 调整选区宽高 / 10px 快速步进 |
| **矢量标注** | `鼠标滚轮`（已选工具或悬停滑块时） | 平滑调节线宽、画笔粗细、字号、序号或圆角半径 |
| **矢量标注** | `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做标注操作 |
| **桌面贴图** | 滚轮 / `Ctrl+滚轮` / `0` / 双击 | 缩放（20%–500%）/ 调透明度 / 还原 100% / 关闭贴图 |
| **桌面贴图** | `E` / `T` | 贴图进入二次矢量标注 / 对贴图直接 OCR 识别 |
| **桌面贴图** | `R` / `Shift+R` / `H` / `V` | 顺时针旋转 90° / 逆时针旋转 90° / 水平镜像 / 垂直镜像 |
| **通用** | `Esc` / 右键 | 退出当前工具、清除选区或取消退出（任意焦点全局生效） |

---

## OCR 引擎配置指南

在系统托盘右键打开 **设置中心 → 文字识别** 即可切换与配置：

1. **本地 OCR（默认）**：点击「自动检测本地路径」自动填充本机 OCR 组件与运行库目录，直接走内置 MMMojo 原生直连，无需额外下载桥接程序。
2. **Windows 原生 OCR**：无需任何配置，自动调用 Windows 系统离线语言包（如需中英文识别请确认系统已安装对应语言包）。
3. **AI 多模态 OCR**：在协议下拉框选择 `OpenAI 兼容`、`Ollama 原生` 或 `Anthropic`，手动填写接口地址、模型名称与 API Key（本地 Ollama 留空 Key 即可），点击「测试 AI 连接」验证连通性。
4. **自动回退机制**：默认勾选「首选引擎未配置或不可用时自动回退至 Windows 原生 OCR」，保证随时可用。

---

## 工程架构（Cargo Workspace）

```text
RustPin/
├── Cargo.toml                      # Workspace 根配置与 Release 体积/LTO 优化参数
├── rustfmt.toml                    # 统一代码格式化规范
├── .github/workflows/ci.yml        # GitHub Actions 自动化 fmt / clippy / test / 构建
├── scripts/package.ps1             # 一键打包便携绿色版 ZIP 与 SHA256 校验脚本
├── assets/
│   ├── app.manifest                # Windows PerMonitorV2 DPI 感知清单
│   ├── app.rc                      # Windows 资源嵌入脚本（图标 + 清单）
│   └── icon.ico / icon.png / .svg  # 应用与系统托盘图标资源
└── crates/
    ├── rustpin-core/               # 物理像素几何、色彩与 HDR ACES 色调映射、帧缓冲与 PNG 编码
    ├── rustpin-platform/           # Windows HAL：DPI、单实例锁、多屏枚举、DWM+UIA 吸附、自定义热键、托盘、剪贴板、保存
    ├── rustpin-capture/            # 抓屏后端：DXGI Desktop Duplication + GDI 无缝兜底
    ├── rustpin-ocr/                # 多引擎 OCR 抽象（Local MMMojo / Win 原生 / PP-OCR / AI 三协议）与按需翻译
    ├── rustpin-stitch/             # 长截图纵向拼接引擎：动态掩码、零偏移校验、羽化融合与缩略图采样
    ├── rustpin-recorder/           # 区域录屏引擎：Media Foundation MP4 (H.264+AAC) + WASAPI 音频 + 零依赖 GIF89a
    └── rustpin-app/                # 主程序：多屏 Overlay、矢量画布、统一主题、设置/历史/贴图/OCR/长截图/录屏/更新检查
```

---

## 本地开发与构建

### 环境要求
- Windows 10 / 11（x64）
- [Rust 工具链](https://rustup.rs/)（`x86_64-pc-windows-msvc`）
- Visual Studio 2022 或 Build Tools（需勾选 **使用 C++ 的桌面开发**）

### 常用开发命令

```powershell
# 调试运行（带控制台 tracing 日志）
cargo run -p rustpin-app

# 开启详细调试日志
$env:RUST_LOG="debug"; cargo run -p rustpin-app

# 运行全部单元测试
cargo test --workspace

# 静态检查（零警告质量门禁）
cargo clippy --workspace --all-targets -- -D warnings

# 统一代码格式化
cargo fmt --all
```

### 编译与打包便携绿色版

Release 配置已内置 `opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`，并自动隐藏控制台窗口、内嵌应用图标与 DPI 清单：

```powershell
# 编译单文件可执行程序（输出至 target/release/rustpin.exe）
cargo build --release

# 或一键打包生成便携版 ZIP 与 SHA256 校验文件
powershell -ExecutionPolicy Bypass -File scripts/package.ps1
```

> 提示：如果 `rustpin.exe` 正在系统托盘中运行，重新编译前请先右键托盘图标选择 **退出** 以释放文件占用。

---

## 常见问题（FAQ）

- **为什么自定义全局快捷键不允许单独设置 `A` 或 `1`？**  
  全局热键会拦截所有应用的键盘输入，为避免影响日常打字，单键仅允许 `F1~F12`、`PrintScreen`、`Insert`、`Pause`，其余按键需搭配 `Ctrl` / `Alt` / `Shift` 组合使用。
- **录屏保存的文件在哪里？**  
  默认保存至当前用户的 `图片（Pictures）` 目录，文件名为 `RustPin_<时间戳>.mp4` 或 `.gif`；录屏完成后会弹窗显示完整路径。
- **配置文件与截图历史保存在哪里？**  
  统一存放在 `%APPDATA%\RustPin\` 目录，可在 **设置中心 → 系统 / 关于 → 打开配置目录** 一键直达。

---

## License

本项目基于 [MIT License](https://opensource.org/licenses/MIT) 开源，欢迎提交 Issue 与 Pull Request！
