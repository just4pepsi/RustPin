# RustPin

一款基于 Rust 打造的极致轻量、毫秒级唤醒的 Windows 桌面截图与贴图工具（单文件绿色版，Release 体积约 **900 KB**，零额外运行时依赖）。

## 已实现特性

- **多屏与混合 DPI 适配**：内置 `PerMonitorV2` 清单，每块显示器独立创建物理像素 1:1 贴合的全屏 Overlay，无模糊与坐标偏移。
- **高性能抓屏管线**：优先使用 DXGI Desktop Duplication（支持 HDR FP16 → ACES 色调映射），受限或静止桌面自动无缝回退至 GDI `BitBlt`。
- **交互与浮动工具栏**：拉框选区、拖拽移动、8 向缩放、11×11 放大镜实时取色（`HEX / RGB`）、原生 ClearType 字体与毛玻璃浮动操作栏。
- **桌面贴图（Pin）**：支持多张独立置顶贴图，左键拖动、滚轮缩放、`Ctrl+滚轮` 调透明度、`Ctrl+C` 复制、`Ctrl+S` 保存。
- **双格式剪贴板与导出**：同时写入 `CF_DIBV5` 与 `PNG` 剪贴板格式，支持系统保存对话框导出 PNG。
- **系统托盘与单实例锁**：常驻系统托盘，防重复启动，支持全局热键冲突自动回退。

## 快捷键说明

| 场景 | 快捷键 | 功能 |
| --- | --- | --- |
| 全局 | `F1`（冲突回退 `Ctrl+1` / `Alt+A`） | 唤起截图（也可双击托盘图标） |
| 选区 | `Enter` / `Ctrl+C` / 双击选区 | 复制选区图片到剪贴板 |
| 选区 | `Ctrl+S` | 另存为 PNG |
| 选区 | `F3` / `T` | 将选区贴图到桌面 |
| 选区 | `Ctrl+A` | 全选桌面 |
| 取色 | `Shift` / `C` | 切换 `HEX / RGB` / 复制当前像素色值 |
| 微调 | `W A S D` / 方向键 | 1px 移动光标 / 选区（`Ctrl+方向键` 10px） |
| 通用 | `Esc` / 右键 | 清除选区或退出截图 / 关闭当前贴图 |
| 贴图 | 滚轮 / `Ctrl+滚轮` | 缩放贴图（20%–500%）/ 调节透明度 |

## 目录结构

```text
RustPin/
├── Cargo.toml                  # Workspace 配置与 Release 优化参数
├── rustfmt.toml                # 代码格式化规范
├── assets/app.manifest         # Windows PerMonitorV2 DPI 清单
└── crates/
    ├── rustpin-core/           # 物理像素几何、色彩与 HDR 色调映射、帧缓冲与 PNG 编码
    ├── rustpin-platform/       # Windows HAL：DPI、单实例锁、多屏枚举、热键、托盘、剪贴板、保存
    ├── rustpin-capture/        # 屏幕捕获：DXGI Desktop Duplication + GDI 兜底
    └── rustpin-app/            # 主程序：多屏 Overlay、状态机、毛玻璃渲染器、ClearType 文字、贴图窗口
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

项目已在 `Cargo.toml` 中配置了 `lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`，Release 模式下自动隐藏控制台窗口并内嵌 `PerMonitorV2` 清单：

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

完整分阶段规划见 [Rust截图软件技术路线.md](Rust截图软件技术路线.md)。

## License

MIT
