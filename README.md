<div align="center">

<img src="assets/icon.svg" alt="RustPin Logo" width="88" />

# RustPin

**一款轻量、顺手的 Windows 截图、标注与贴图工具**

[![Version](https://img.shields.io/badge/Version-v1.0.3-2589FF.svg)](https://github.com/just4pepsi/RustPin/releases/tag/v1.0.3)
[![Windows](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D6.svg?logo=windows)](https://github.com/just4pepsi/RustPin/releases)
[![Size](https://img.shields.io/badge/Single%20File-~10%20MB-2EA043.svg)](https://github.com/just4pepsi/RustPin/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

<br />

<img src="docs/media/demo.gif" alt="RustPin 截图、标注、圆角与贴图演示" width="900" />

<sub>从框选、标注、调圆角到桌面贴图，一套免安装单文件工具轻松搞定。</sub>

<br />

[下载最新版](https://github.com/just4pepsi/RustPin/releases/latest) ·
[1080p 演示视频](docs/media/rustpin-v1.0.0-demo.mp4) ·
[更新日志](CHANGELOG.md)

</div>

---

## RustPin 是什么？

RustPin 是一款面向 Windows 的开源桌面截图工具，体积约 10 MB、双击即用、无需安装。

平时写文档、做教程、查资料、沟通问题时，你可以用它快速完成：

- **截图框选**：自动吸附窗口与界面元素，自带像素放大镜与快捷键引导，也能一键直接复制到剪贴板。
- **重点标注**：用矩形、箭头、折线、画笔、文字、序号、马赛克和水印标出重点，支持撤销重做。
- **桌面贴图**：把截图或剪贴板里的图片、文字、颜色值钉在屏幕最上层，边看边写不来回切窗口。
- **文字识别与翻译**：识别图片里的文字并一键复制，按需显示译文，也支持划选文字直接翻译。
- **长截图与录屏**：纵向/横向拼接长网页与长表格；录制指定区域导出 MP4 或 GIF。

---

## 使用演示

### 1. 智能框选与取色引导

按 **`F1`** 即可开始截图，移动鼠标自动吸附窗口或控件，拖拽自由框选；右侧实时提供像素放大镜与快捷键提示。

<p align="center">
  <img src="docs/media/feature-select.png" alt="智能框选与像素放大镜" width="880" />
</p>

### 2. 标注重点与圆角调节

框选后直接用工具栏画矩形、箭头、文字、序号、马赛克或水印；顶部可直接拖动滑块调整截图圆角，完成后按 **`Enter`** 复制或 **`Ctrl+S`** 保存。

<p align="center">
  <img src="docs/media/feature-capture.png" alt="截图矩形与箭头标注" width="880" />
</p>

### 3. 桌面贴图对照

按 **`F2`** 将标注好的截图固定在桌面最上层（或按 **`F3`** 把剪贴板内容贴上屏）。拖动位置、滚轮缩放、**`Ctrl+滚轮`** 调节透明度，右键还可二次编辑、识别文字、旋转与镜像。

<p align="center">
  <img src="docs/media/feature-pin.png" alt="桌面圆角贴图悬浮效果" width="880" />
</p>

### 4. 外观与设置中心

右键托盘图标打开 **设置中心**，支持浅色 / 深色 / 跟随系统主题、主题强调色、自定义应用图标、三套工具栏自由编排、快捷键录制以及自动保存文件名模板。

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/media/settings-appearance.png" alt="设置中心浅色模式" />
      <br /><sub>浅色模式 · 主题色、图标与贴图预览</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/media/settings-appearance-dark.png" alt="设置中心深色模式" />
      <br /><sub>深色模式 · 图标与界面自适应</sub>
    </td>
  </tr>
</table>

---

## 下载与安装

1. 打开 [GitHub Releases](https://github.com/just4pepsi/RustPin/releases/latest)。
2. 下载 **`rustpin.exe`**（Windows x64 单文件便携版），同一页面提供 `rustpin.exe.sha256` 校验文件。
3. 放到任意文件夹双击即可运行，首次启动后驻留在系统托盘：
   - **单击/双击托盘图标**：唤起截图
   - **右键托盘图标**：截图、截图并复制、延迟截图、历史记录、打开目录、设置中心与退出

> 校验文件完整性（PowerShell）：`Get-FileHash .\rustpin.exe -Algorithm SHA256`

---

## 常用快捷键

| 快捷键                  | 功能                                       |
| :---------------------- | :----------------------------------------- |
| **`F1`**                | 开始截图（支持直接截取打开的托盘右键菜单） |
| **`F4`**                | 框选后直接复制到剪贴板，不弹工具栏         |
| **`F2`**                | 将当前截图贴到桌面最上层                   |
| **`F3`**                | 把剪贴板中的图片、文字或颜色值贴到桌面     |
| **`Shift+F3`**          | 隐藏 / 显示全部桌面贴图                    |
| **`Enter`**             | 复制当前截图选区                           |
| **`Ctrl+S`**            | 保存当前截图为 PNG                         |
| **`Ctrl+Z` / `Ctrl+Y`** | 撤销 / 重做                                |
| **`T`**                 | 识别选区文字并按需翻译                     |
| **`L`**                 | 对当前选区进行长截图                       |
| **`G`**                 | 对当前选区进行录屏（MP4 / GIF）            |
| **`Alt+V`**             | 打开全局剪贴板历史弹窗                     |
| **`Alt+C`**             | 划选文字快捷翻译                           |
| **`M`**                 | 显示 / 隐藏像素标尺                        |
| **`Esc`**               | 取消当前操作或关闭贴图                     |

所有快捷键均可进入 **设置中心 → 快捷键** 按个人习惯重新设置。

---

## 常见问题

- **需要安装吗？** 不需要，下载 `rustpin.exe` 双击即用。
- **文件保存在哪里？** 截图和录屏默认保存在 `图片\RustPin`，配置与历史保存在 `%APPDATA%\RustPin`，均可在设置中心调整。
- **如何退出程序？** 右键系统托盘图标选择 **退出**；关闭截图框或贴图窗口不会退出后台程序。
- **Windows Server 2016 能用吗？** 截图、标注、贴图、保存、长截图等核心功能均可正常使用；录屏 MP4 需要安装系统 Desktop Experience 组件。

## 从源码构建

需要 Windows 10 / 11、Rust 工具链和 Visual Studio 2022 C++ 桌面开发组件：

```powershell
cargo run --release -p rustpin-app
cargo test --workspace
cargo build --release
```

更多开发约定见 [CONTRIBUTING.md](CONTRIBUTING.md)。

---

## 反馈与交流

欢迎扫码加入 [腾讯文档 - RustPin 问题反馈群](https://docs.qq.com/doc/DSmdNaGpNaGxtaHJR)，交流使用心得或提交建议。

## License

本项目基于 [MIT License](LICENSE) 开源，欢迎提交 Issue 与 Pull Request。
