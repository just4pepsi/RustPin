# RustPin

一款基于 Rust 打造的极致轻量、毫秒级唤醒的 Windows 桌面截图、标注、贴图、OCR 翻译、长截图与区域录屏工具（单文件绿色版，Release 体积约 **1.2 MB**，零额外运行时依赖）。

## 已实现特性

- **多屏与混合 DPI 适配**：内置 `PerMonitorV2` 清单，每块显示器独立创建物理像素 1:1 贴合的全屏 Overlay，无模糊与坐标偏移。
- **高性能抓屏管线**：优先使用 DXGI Desktop Duplication（支持 HDR FP16 → ACES 色调映射），受限或静止桌面自动无缝回退至 GDI `BitBlt`。
- **智能吸附与全局快捷键引导**：结合 DWM 窗口轮廓与后台异步 UIA 控件树自动吸附最小 UI 单元，支持滚轮切换父/子元素层级、`Tab` 切换窗口/元素检测模式；唤起截图时左下角显示自动避让的深色快捷键提示卡（光标或选区靠近时自动上移至左上角/右侧）。
- **矢量标注与画布直接编辑**：
  - 支持矩形/圆角矩形、椭圆（可填充）、5 种线型、7 种箭头、自由画笔、文字（含 Win32 中文 IME 候选框精准跟随）、5 种样式序列号、马赛克/高斯模糊与橡皮擦，支持 `Ctrl+Z / Ctrl+Y` 撤销重做。
  - 图形绘制后自动呈现 **8 向方形缩放控点**与**画布内圆角拖拽控点**，可直接移动、缩放与实时调节圆角（直至拉满为胶囊形）；样式条内置圆角一键预设（`直角 / 8 / 24 / 胶囊`）与悬浮滑块，均支持鼠标滚轮平滑调节。
- **桌面贴图（Pin）**：支持多张独立置顶贴图，左键拖动、滚轮缩放、`Ctrl+滚轮` 调透明度、**双击快速关闭**、`Ctrl+C` 复制、`Ctrl+S` 保存。
- **可扩展多引擎 OCR 与截图翻译**：通过统一 `OcrProvider` 抽象接口支持本地 OCR、Windows 原生 OCR、PP-OCR 与 AI 模型 OCR；工具栏或快捷键 `T` 一键识别并弹出可复制译文浮窗。
- **长截图滚动拼接**：镂空鼠标穿透置顶采集框、无光标闪动自动向下滚动与手动滚动双模式、自动排除滚动条与固定顶/底栏、零偏移防误扩校验、无边框实时缩略图预览（蓝框总览 + 绿框当前视口），支持一键复制、保存与贴图。
- **区域 GIF 录屏**：零外部依赖实时 256 色量化 + LZW GIF89a 编码，支持带指向箭头的**录制延迟**（`无延迟 / -1s ~ -10s`）与**录制帧率**（`15 / 24 / 30 / 60FPS`）悬浮选择弹窗、暂停/继续与一键导出。
- **统一主题与系统集成**：主截图、长截图、录屏工具栏共用 `theme.rs` 与 `floating_ui.rs` 样式配置与悬浮组件；内嵌应用图标、常驻系统托盘、单实例互斥锁、全局 `Esc` 退出以及 `CF_DIBV5 + PNG` 双格式剪贴板。

## 快捷键说明

| 场景 | 快捷键 | 功能 |
| --- | --- | --- |
| 全局 | `F1`（冲突自动回退 `Ctrl+1` / `Alt+A`） | 唤起截图（也可双击托盘图标） |
| 选区 | `Enter` / `Ctrl+C` / 双击选区 | 复制选区图片到剪贴板 |
| 选区 | `Ctrl+S` | 另存为 PNG |
| 选区 | `Ctrl+T` / `F3` | 将选区贴图到桌面 |
| 选区 | `L` / `G` | 启动长截图 / 启动区域录屏 |
| 选区 | `T` | 识别并翻译选区文字 |
| 选区 | `Ctrl+A` | 全选桌面 |
| 吸附 | `鼠标滚轮`（未框选时） | 切换当前光标下的上层 / 下层 UI 元素 |
| 吸附 | `Tab`（未框选时） | 切换「检测窗口内 UI 元素」与「仅检测顶层窗口」 |
| 取色 | `Shift` / `C` | 切换 `HEX / RGB` 格式 / 复制当前像素色值 |
| 微调 | `W / A / S / D` | 1px 逐像素移动光标 |
| 微调 | `方向键` / `Shift+方向键` / `Ctrl+方向键` | 1px 移动选区 / 调整选区大小 / 10px 步进 |
| 标注 | `鼠标滚轮`（已选工具或悬停滑块时） | 平滑调节画笔/边框粗细、字号、序号大小或圆角半径 |
| 标注 | `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做上一步标注 |
| 贴图 | 滚轮 / `Ctrl+滚轮` / 双击贴图 | 缩放贴图（20%–500%）/ 调节透明度 / 关闭贴图 |
| 通用 | `Esc` / 右键 | 退出当前工具、清除选区或取消退出（全局生效） |

## 目录结构

```text
RustPin/
├── Cargo.toml                      # Workspace 配置与 Release 体积/性能优化参数
├── rustfmt.toml                    # 代码格式化规范
├── Rust截图软件技术路线.md            # 架构设计与分阶段开发路线图
├── assets/
│   ├── app.manifest                # Windows PerMonitorV2 DPI 感知清单
│   ├── app.rc                      # Windows 资源脚本（内嵌图标与清单）
│   └── icon.ico / icon.png / .svg  # 应用与托盘图标资源
└── crates/
    ├── rustpin-core/               # 物理像素几何、色彩与 HDR 色调映射、帧缓冲与 PNG 编码
    ├── rustpin-platform/           # Windows HAL：DPI、单实例锁、多屏枚举、UIA 控件采集、热键、托盘、剪贴板、保存
    ├── rustpin-capture/            # 屏幕捕获：DXGI Desktop Duplication + GDI 兜底
    ├── rustpin-ocr/                # 多引擎 OCR 抽象（本地 / Win 原生 / PP-OCR / AI OCR）与翻译流水线
    ├── rustpin-stitch/             # 长截图纵向拼接引擎：动态掩码、零偏移防误扩、羽化融合与缩略图采样
    ├── rustpin-recorder/           # 零依赖区域 GIF 录屏引擎：实时 256 色量化与 LZW GIF89a 编码
    └── rustpin-app/                # 主程序：多屏 Overlay、矢量画布、统一主题与公共悬浮 UI、贴图/翻译/长截图/录屏交互
```

## 本地开发

### 环境要求

- Windows 10 / 11（x64）
- [Rust 工具链](https://rustup.rs/)（`x86_64-pc-windows-msvc`）
- Visual Studio 2022 或 Build Tools（需勾选 **使用 C++ 的桌面开发**）

### 常用开发命令

```powershell
# 调试运行（带控制台 tracing 日志）
cargo run -p rustpin-app

# 开启更详细的调试日志
$env:RUST_LOG="debug"; cargo run -p rustpin-app

# 运行全部单元测试
cargo test --workspace

# 静态检查（零警告要求）
cargo clippy --workspace --all-targets -- -D warnings

# 统一代码格式化
cargo fmt --all
```

## 打包发布

项目已在 `Cargo.toml` 中配置了 `lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`，Release 模式下自动隐藏控制台窗口并内嵌应用图标与 `PerMonitorV2` 清单：

```powershell
# 编译 Release 单文件可执行程序
cargo build --release
```

编译产物位于：

```text
target/release/rustpin.exe
```

该文件即为完整的便携绿色版，无需附带任何 DLL 或外部资源文件，可直接分发或压缩发布：

```powershell
# 打包为便携版 ZIP
Compress-Archive -Path target/release/rustpin.exe -DestinationPath RustPin-windows-x64.zip -Force
```

> 注意：如果 `rustpin.exe` 正在系统托盘中运行，重新执行 `cargo build --release` 前请先右键托盘图标点击 **Exit** 退出旧进程。

## 技术路线

完整架构演进与分阶段开发进度见 [Rust截图软件技术路线.md](Rust截图软件技术路线.md)。

## License

MIT
