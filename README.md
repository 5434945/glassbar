<div align="center">

<img src="assets/glassbar-preview.png" alt="GlassBar Icon" width="112" height="112" />

# GlassBar

**极轻、极稳的纯原生 Rust Windows 10 / 11 任务栏透明与毛玻璃工具**

*Lightweight, rock-solid native Rust taskbar transparency & frosted blur utility for Windows 10 & Windows 11 (21H2 – 26H2)*

[![Rust](https://img.shields.io/badge/Rust-1.80%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(21H2~26H2)-0078D4?logo=windows11)](https://www.microsoft.com/windows)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

</div>

---

## 为什么做 GlassBar？

Windows 11（特别是 24H2 / 25H2 / 26H2 Build 26300+）更新任务栏 XAML 结构后，老牌任务栏透明工具经常出现失效、点任务栏变黑、远程控制软件关闭透明开关后不恢复，或者后台常驻几十 MB 内存的问题。

**GlassBar** 从零使用纯原生 Rust + Win32 / COM / XAML Diagnostics API 重写，**零 Electron / WebView2 / WinUI3 / .NET 依赖**，专为现代 Windows 11 打造：

- **极致轻量**：主程序 `glassbar.exe` 约 **400 KB**，注入模块 `glassbar_tap.dll` 约 **150 KB**；常驻后台工作集内存 **< 1 MB**（私有提交 **~1.8 MB**），静置 **0% CPU**，并主动禁用 IMM32 / TSF 输入法注入，杜绝第三方输入法挂钩导致的内存膨胀。
- **精准适配全版本 Win11（并内置 Win10 实验性纯 DWM 模式）**：通过 `ntdll!RtlGetVersion` 自动识别系统内核版本——**Windows 11（Build 22000+，含 24H2/25H2/26H2）** 使用官方 `InitializeXamlDiagnosticsEx` + `IXamlDiagnostics` + `CoreDispatcher::RunAsync` 精准隐藏 `BackgroundFill` / `BackgroundStroke`；**Windows 10（Build < 22000，实验性支持，欢迎提交 `compat_verify.ps1` 实机报告）** 自动切换为纯原生 DWM 合成模式，零注入开销，且所有 COM 回调与后台线程均有 `catch_unwind` 兜底，绝不拖垮 `explorer.exe`。
- **5 种外观模式 + 5 档毛玻璃雾度调节**：支持全透明（Clear）、毛玻璃模糊（Blur）、亚克力磨砂（Acrylic）、纯色（Opaque）与系统默认（Normal）；毛玻璃支持 **20% / 40% / 60% / 80% / 100%** 平滑调节，并针对任务栏点击获焦场景做了 0ms 重绘补偿，点击任务栏永不变黑。
- **苹果风格 VSync 丝滑过渡动画**：内置 `DwmFlush()` 垂直同步双引擎动画（自动适配 60 / 120 / 144 / 240Hz 刷新率），采用 Apple `cubic-bezier(0.25, 1, 0.5, 1)` 快出慢收曲线与非对称时长（进入实化 `220ms` / 释放通透 `280ms`），支持 16ms 极速起手、动画中途无缝打断折返、桌面 ↔ 最大化/分屏 XAML 原生材质柔滑淡入淡出，且静置时线程彻底休眠（**0% CPU**）。可在 `config.toml` 的 `[animation]` 中自由切换 `apple` / `snappy` / `gentle` / `off` 或自定义毫秒时长。
- **三套独立状态规则**：分别支持 **常规桌面**、**窗口最大化**、**分屏 / 拼满屏幕（双栏并排、三栏、四宫格等）** 独立样式；采用零堆分配的 2D X-Sweep 矩形并集算法计算屏幕覆盖率（默认 100% 拼满触发，内置 0.5% 分屏缝隙容差），支持多显示器独立判定。
- **全面自愈与守护**：
  - 自动监听 `TaskbarCreated` 与 `explorer.exe` PID，资源管理器重启后秒级重连恢复；
  - 内核级 `RegNotifyChangeKeyValue`（零轮询 CPU）实时守护系统 `EnableTransparency = 1`，防止远程桌面等软件悄悄关闭透明效果；
  - 完整处理睡眠唤醒、锁屏解锁、配置热重载（5 秒检测文件修改），退出时自动完整还原任务栏。

---

## 视觉效果实拍（Windows 11 26H2）

### 5 种模式对比（含点击任务栏 / 失焦后一致性验证）

![GlassBar 5 Modes Demo](assets/demo-modes.png)

### 毛玻璃模糊 5 档雾度调节（20% → 100%）

![GlassBar Blur Strength Demo](assets/demo-blur-levels.png)

---

## 性能与稳定性实测数据

在 Windows 11 26H2 (`Build 26300.9711`) 上经 50 轮连续切换压测与长时间驻留实测：

| 指标 | 实测结果 |
| :--- | :--- |
| 二进制体积 | `glassbar.exe` ~400 KB + `glassbar_tap.dll` ~150 KB |
| 后台常驻内存（Working Set / Private） | **~0.35 MB** / **~1.8 MB** |
| 句柄 / 线程 / GDI / USER | ~159 Handles / 5 Threads / 7 GDI / 9 USER |
| 屏幕布局扫描耗时（`--bench-scan`） | **~73 µs / 次**（热路径零堆分配） |
| 管道控制延迟（Named Pipe IPC） | **~0.77 ms**（50/50 轮 `S_OK`） |
| 内存 / 句柄泄漏（50 轮压测） | **0.00 MB / 0 句柄泄漏**（`glassbar.exe` 与 `explorer.exe` 均零增长） |

---

## 快速开始

### 方式一：直接下载预编译版本

1. 前往 [Releases](../../releases) 下载最新 `GlassBar-v*-win64.zip` 并解压到任意固定目录（确保 `glassbar.exe` 与 `glassbar_tap.dll` 位于同一文件夹）。
2. 双击运行 `glassbar.exe`（无黑框，静默驻留右下角系统托盘）。
3. 右键点击托盘图标，即可在中文菜单中实时切换：
   - **桌面 / 最大化窗口 / 分屏拼满** 各自的外观样式与顶部分割线开关
   - **毛玻璃模糊程度**（20% ~ 100%）
   - **系统透明开关守护**、**开机自启**、**打开配置文件**、**重新连接任务栏**

### 方式二：从源码编译

环境要求：
- Windows 11（x64）
- [Rust 工具链](https://rustup.rs/)（MSVC target `x86_64-pc-windows-msvc`）
- Visual Studio Build Tools（含 Windows 10/11 SDK，用于 `rc.exe` 嵌入多分辨率图标）

```powershell
git clone https://github.com/5434945/glassbar.git
cd glassbar
cargo build --release --workspace
```

编译产物位于 `target\release\`：
- `target\release\glassbar.exe`
- `target\release\glassbar_tap.dll`

将上述两个文件复制到同一目录即可运行。
> **提示**：如果你在更新已运行版本的 `glassbar_tap.dll`，因为旧 DLL 已被 `explorer.exe` 加载占用，请先退出 GlassBar 并重启一次资源管理器，再覆盖 DLL。

---

## 命令行用法

`glassbar.exe` 既可直接双击作为托盘应用运行，也内置 CLI 诊断与脚本控制能力：

```powershell
.\glassbar.exe --status                  # 查看 Explorer PID、系统透明开关与 TAP 注入状态
.\glassbar.exe --layout                  # 检测当前各显示器最大化 / 分屏拼满面积覆盖率
.\glassbar.exe --dump                    # 导出 Explorer 任务栏 XAML 视觉树匹配详情
.\glassbar.exe --apply clear             # 临时应用模式: clear | blur | acrylic | opaque | normal
.\glassbar.exe --apply blur #00000000 40 # 指定模式、#AARRGGBB 颜色与模糊强度 (0..100)
.\glassbar.exe --restore                 # 立即还原任务栏为系统默认样式
.\glassbar.exe --bench-scan 500          # 压测屏幕窗口覆盖率扫描耗时
.\glassbar.exe --autostart-on            # 开启开机自启（写入 HKCU\...\Run）
.\glassbar.exe --autostart-off           # 关闭开机自启
```

---

## 配置文件说明

首次启动后会在 `glassbar.exe` 同级目录自动生成 `config.toml`（完整注释示例见 [`config.example.toml`](config.example.toml)），修改保存后程序会自动热重载：

```toml
blur_strength = 40          # 毛玻璃 / 亚克力模糊强度 (0..=100)
guard_transparency = true   # 守护 Windows EnableTransparency = 1

[desktop]
mode = "clear"              # clear | blur | acrylic | opaque | normal
color = "#00000000"         # #AARRGGBB，#00000000 表示主题自适应默认着色
hide_line = true            # 隐藏任务栏顶部 1px 分割线

[maximized]
enabled = true
mode = "normal"
color = "#00000000"
hide_line = false

[tiled]
enabled = true
mode = "normal"
color = "#00000000"
hide_line = false
coverage_threshold = 1.0    # 1.0 = 100% 拼满触发（内置 0.5% 分屏缝隙容差）

[animation]
enabled = true
preset = "apple"            # apple (220/280ms) | snappy (140/180ms) | gentle (320/420ms) | off
enter_ms = 0                # 可选自定义进入时长(ms)，0 表示使用 preset 默认值
exit_ms = 0                 # 可选自定义退出时长(ms)，0 表示使用 preset 默认值
```

---

## 项目架构

```text
glassbar/
├── crates/
│   ├── common/          # 共享协议：TAP CLSID、按 PID 隔离的命名管道与指令编解码
│   ├── tap/             # cdylib (glassbar_tap.dll)：XAML Diagnostics 注入与 UI 线程安全控制
│   └── app/             # 主程序 (glassbar.exe)：DWM 合成、2D 分屏扫描、注册表守护、托盘与 CLI
├── assets/              # Fluent 风格多分辨率图标 (.ico/.rc) 与实拍演示图
├── tools/               # 无依赖 Python SDF 图标生成器 & 50 轮稳定性压测脚本
└── config.example.toml  # 配置文件示例
```

### 工作原理简述

1. **XAML 背景层隐藏（`glassbar_tap.dll`）**：通过 `InitializeXamlDiagnosticsEx` 注入到 `explorer.exe`，利用 `IVisualTreeServiceCallback2` 追踪任务栏 `Taskbar.*` 祖先链下的 `BackgroundFill` 与 `BackgroundStroke`，并通过 `ICoreDispatcher::RunAsync` 在 UI 线程安全控制其可见性与不透明度。
2. **DWM 实时合成（`glassbar.exe`）**：通过 `SetWindowCompositionAttribute` 为每个显示器任务栏应用视觉校验过的 DWM `TransparentGradient` / `BlurBehind` / `AcrylicBlurBehind` / `Gradient` 策略，并配合轻量 `explorer.exe` 专属前景钩子防止点击任务栏时 DWM 被系统重置。
3. **事件驱动状态机**：仅在启用最大化或分屏规则时动态挂接 `SetWinEventHook`；结合 100ms 防抖与 `K32EmptyWorkingSet` 内存回收，保证日常运行极低资源占用。

---

## 测试、多版本兼容验证与图标生成

```powershell
# 运行单元测试（含 2D 分屏并集面积与 Win10/Win11 版本判定验证）
cargo test --workspace

# 一键跨版本兼容性验收（适用于 Win10 / Win11 实机或虚拟机）
# 自动采集系统 Build、--status/--dump、测试 5 种模式点击与失焦像素，并输出对比长图与 Markdown 报告
powershell -ExecutionPolicy Bypass -File tools/compat_verify.ps1

# 重新生成多分辨率 Fluent 图标 (需 Python 3，零第三方依赖)
python tools/gen_icon.py

# 运行 50 轮稳定性与零泄漏压测（需先部署 dist/）
powershell -ExecutionPolicy Bypass -File tools/stress_test.ps1
```

如你在其他 Windows 10/11 版本或 Insider 预览版上进行了测试，欢迎通过 [Compatibility Report](../../issues/new?template=compatibility.yml) 提交 `compat_verify.ps1` 的报告与截图！

---

## License

本项目基于 [MIT License](LICENSE) 开源。
