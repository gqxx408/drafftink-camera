# Windows 构建指南（Win10/11 优先，Win7 见附注）

> **★ 2026-11-03 v0.3 更新：GStreamer 已彻底移除**（迁移 checklist §19 全部落地）——
> `gst` feature 与依赖已删，`default = ["hid"]`；UVC 采集/枚举/热插拔由 `video/`
> 模块的 `cameras` crate（Windows 走 Media Foundation）承接；`cargo build --release`
> 即得零外部依赖 exe。本文 §3.2 GStreamer 安装章节保留为历史参考，不再需要。
> 旧预览链路（capture/）仅剩纯 Rust 彩条/图片源；真机采集一律走设置 → 设备台账。

> 当前主战场在 WSL Fedora（Linux）。本文说明如何在 Windows 上产出 `.exe`/`.msi`。
> 本机已验证的事实：Rust 默认工具链 `stable-x86_64-pc-windows-msvc` ✓；
> **Git Bash 里 `link` 会被解析为 Git 自带 coreutils link.exe，MSVC 环境变量（INCLUDE/LIB）未建立**——
> 直接在 Git Bash 跑 `cargo build` 会报 `LNK1561: 必须定义入口点`。

---

## 路线 0：WSL 内交叉编译 → msvc exe（✅ 已实测打通，2026-11-03）

**可行性结论：可行且已在 WSL 内跑通**——`--no-default-features` 下整条 tauri 栈
（含 webview2-com-sys）交叉编译 + `tauri-winres` 资源嵌入 + lld-link 链接全部通过，
产出真 exe。`--features hid` 也通过（hidapi crate 在 Windows target 走原生 Win32 实现，纯 Rust）。

### 实测环境与命令（WSL Fedora 44）

```bash
# 一次性：cargo-xwin + llvm（llvm-rc 供 tauri-winres 嵌资源）+ xwin SDK 缓存
sudo dnf install -y llvm            # 提供 /usr/bin/llvm-rc
cargo install cargo-xwin             # 本机已是 0.23.1
# xwin SDK 缓存：~/.xwin（CRT 14.44 已就位）

cd src-tauri
cargo xwin check --target x86_64-pc-windows-msvc --no-default-features
cargo xwin check --target x86_64-pc-windows-msvc --no-default-features --features hid
cargo xwin build --target x86_64-pc-windows-msvc --no-default-features
# 产物：target/x86_64-pc-windows-msvc/debug/drafftink-whiteboard.exe（+ .pdb）
```

### 交叉时修掉的两个项目 bug（已修）

1. `capture/camera.rs` 非 Linux 的 `usb_ids_for` stub 是私有 fn，而 commands.rs 无条件导入 → 已改 `pub(crate)`
2. `tauri-winres` 需要 `llvm-rc`（rc.exe 的 Linux 替代）→ `dnf install llvm`

### 交叉路线的边界（重要）

| 项 | 状态 |
|----|------|
| `--no-default-features` / `--features hid` | ✅ 实测通过 |
| `gst` feature | ❌ 不可交叉（需要 Linux 侧链接 Windows 版 GStreamer，无解） |
| `cargo xwin build` 出**裸 exe** | ✅ 但需 exe 同目录带 `WebView2Loader.dll`（webview2-com-sys 包内有），无 bundler |
| `tauri build`（msi/nsis 安装包） | ❌ Linux 上无 Windows bundler —— 安装包仍在 Windows 机/CI 出 |
| 运行验证 | exe 拷到 Windows 机运行（Win10/11 + WebView2 Runtime）；Win7 需 §12 方案 |
| 真机采集（UVC） | ✅ `mfvideosrc` 管线代码已适配（2026-11-03，见 §3.2"代码适配"）；gst 交叉编译仍不可行，需在 Windows 机按路线 B 原生构建后真机验证 |

**建议分工**：日常快速验证 / 无安装包分发 → 交叉；正式安装包 → Windows 机原生或 CI（§14）。

---

## 路线对比

| 路线 | 产物 | 复杂度 | 说明 |
|------|------|--------|------|
| A. 原生构建（`--no-default-features`） | exe/msi，白板+合成预览+拍照+设置 | 低 | 无真机采集/补光，先跑通 UI 全链路 |
| B. 原生构建（gst + hid 全开） | 全功能 | 中 | 需装 GStreamer MSVC；`mfvideosrc` 管线分支已落地（见 §3.2），待真机验证 |
| C. Win7 兼容构建 | Win7 exe | 高 | nightly + build-std + oldwin + WebView2 109（见开发文档 §12/§13） |
| Linux 交叉编译 → Win | — | 不推荐 | gst/hid 依赖交叉基本不可行；用 CI windows runner 替代（文档 §14） |

---

## 路线 A：Win10/11 骨架构建（推荐起步）

### 1. 前置（一次性）

- **VS Build Tools**（勾选 "使用 C++ 的桌面开发"）——提供 MSVC 编译器与 Windows SDK
- **rustup**（默认 msvc 工具链即可，本机已具备）
- **Node.js 18+**
- WebView2 Runtime：Win10/11 一般自带；缺失时 tauri 安装器会自动装

### 2. 代码放本地盘（重要）

`//wsl.localhost/...` UNC 路径上做 Windows 构建又慢又不可靠，且 Git Bash 的 `link` 解析会捣乱。
把仓库克隆/复制到本地盘：

```powershell
# 二选一：git clone（有远端时）；或直接复制
robocopy \\wsl.localhost\FedoraLinux-44\home\guo\projects\drafftink-camera D:\dev\drafftink-camera /MIR /XD target node_modules target-win
cd D:\dev\drafftink-camera
```

### 3. 在 VS 开发者环境里构建（关键！）

不要用普通 Git Bash。用 **"x64 Native Tools Command Prompt for VS"**（开始菜单搜 Native），
或在当前终端先导入 MSVC 环境：

```bat
:: 找到你的 VS 版本路径（Community/BuildTools）
"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"

:: 校验：link 必须指向 MSVC 的 link.exe（不是 Git 的 usr/bin/link）
where link
```

### 4. 构建命令

```bat
cd /d D:\dev\drafftink-camera\src-frontend
npm install --registry=https://registry.npmmirror.com
npm run build

cd /d D:\dev\drafftink-camera\src-tauri
cargo build --no-default-features --release
:: 或出安装包（会自动先跑前端构建）：
:: npx tauri build --no-default-features

:: 产物
::   target\release\drafftink-whiteboard.exe
::   target\release\bundle\msi\*.msi / bundle\nsis\*.exe
```

### 5. 路线 A 能用什么 / 不能用什么

| 功能 | 状态 |
|------|------|
| 白板批注（笔/橡皮/撤销/12 色/3 粗细） | ✅ |
| 预览：彩条/动画帧/图片源 + 拍照落盘 + 缩略图 | ✅（纯 Rust 预览引擎，不依赖 gst） |
| MJPEG 流直连 / 热插拔 UI / 模式联动 UI | ✅（相机列表为空属预期） |
| 真实相机采集（UVC）、补光灯（HID） | ⬜ 走路线 B |
| 设置里降噪/透视校正 | ⬜ 管线未实现（UI 占位） |

---

## 路线 B：全功能构建（gst + hid）

### 3.1 hidapi（零负担）

`hidapi` crate 在 Windows 上用 **原生 Win32 API 实现**（不链接 C 库），无需任何额外安装：

```bat
cargo build --no-default-features --features hid --release
```

真机插展台后，补光灯控制即可真机验证（闸门规则不变，见 `real-machine-checklist.md`）。

### 3.2 GStreamer（重量级）

1. 安装 [GStreamer MSVC 版](https://gstreamer.freedesktop.org/download/)，**选 MSVC x86_64，不要 MinGW**。
   **1.28+ 是单一 Inno Setup 安装器**（不再有 runtime+devel 两个 MSI），安装类型选
   "Runtime and development headers"（= devel）；且安装器会在你填的目录后**自动追加 `msvc_x86_64` 子目录**。
   本机实测（2026-11-03，1.28.8）：填 `C:\gstreamer\1.0\msvc_x86_64` → 实际装到
   `C:\gstreamer\1.0\msvc_x86_64\msvc_x86_64`
2. 环境变量（用户级即可；**路径必须含实际多出的那层子目录**）：
   ```bat
   set PKG_CONFIG=C:\gstreamer\1.0\msvc_x86_64\msvc_x86_64\bin\pkg-config.exe
   set PKG_CONFIG_PATH=C:\gstreamer\1.0\msvc_x86_64\msvc_x86_64\lib\pkgconfig
   :: PATH 追加：C:\gstreamer\1.0\msvc_x86_64\msvc_x86_64\bin（运行时 DLL）
   ```
   **坑（已实测踩到）**：PATH 里若有 `E:\msys2\usr\bin`，MSYS2 的 pkg-config 会被优先找到——
   它按 Unix 习惯用 `:` 分隔路径，把 `C:\gstreamer\...` 拆成 `C` + `\gstreamer\...` 两个无效条目。
   **必须显式设 `PKG_CONFIG` 指向 GST 自带的原生 pkg-config.exe** 绕开。
   验证：`pkg-config --modversion gstreamer-1.0` → `1.28.8.1`
3. `cargo build --release`（gst feature 默认开）
4. 运行时需要 runtime 包的 DLL 在 PATH（或打包进 bundle）

**代码适配（✅ 已完成，2026-11-03）**：`capture/camera.rs` 已按平台分支——
- **源元素**：Windows 用 `mfvideosrc`（gst-plugins-bad 的 mediafoundation 插件，安装器选 complete 即含），
  Linux 仍 `v4l2src`；尾段 `→ decodebin → videoconvert → video/x-raw,RGB → appsink` 两平台共用
- **设备参数**：`VideoSource::Uvc.device` 在 Windows 上三选一（`parse_mf_device_arg` 纯函数分发）：
  `\\?\` 开头 -> `device-path`（MF 符号链接）；纯数字 -> `device-index`；其余 -> `device-name`（展示名回退，选不中确定性失败）
- **设备串程序化设属性**（`ElementFactory`），不拼 gst-launch 字符串——MF 符号链接含 `\ # { }` 转义雷区
- **设备枚举**：gst DeviceMonitor("Video/Source")，按 `device.api == "mediafoundation"` 过滤
  （同机 ksvideosrc 会为同一相机多列一项）；后端标识 "gst-mf"
- **VID/PID**：直接从符号链接解析（`\\?\usb#vid_xxxx&pid_xxxx&...`，`parse_usb_ids_from_symlink` 纯函数），
  无需 SetupAPI；希沃型号探测（能力矩阵命中）跨平台生效
- **已知边界**：Windows 热插拔暂无事件（MF 设备提供者无 hotplug，`CameraWatcher` 静默，列表可手动刷新）；
  对焦/亮度对比度 MF 控制通道（KsControl/IAMCameraControl）仍待 Phase 6——
  `focus_once` 与模式亮度联动在 Windows 目前只打日志
- 管线行为契约不变：设备打不开/协商失败 -> `HW_IO` -> 上层降级彩条；profile caps 两级降级照旧

---

## 附：Win7（路线 C 摘要）

完整方案在开发文档 §12/§13，要点：`x86_64-win7-windows-msvc`（Tier 3，nightly `-Z build-std`
从源码编 std）+ `oldwin`（YY-Thunks/VC-LTL）+ WebView2 109 固定版分卷 + `cargo-xwin` 交叉。
等 Win10/11 路线 B 稳定后再启动。

---

## 常见坑（已实测）

| 症状 | 原因 | 处理 |
|------|------|------|
| `LNK1561: 必须定义入口点` | MSVC 环境未建立 / link.exe 被 Git 的抢了 | 用 x64 Native Tools 环境 + `where link` 校验 |
| UNC 路径下构建奇慢/报错 | `//wsl.localhost/...` 跨文件系统 | clone 到本地盘 |
| WSL 与 Windows 产物互相覆盖 | 共用 `target/` | Windows 构建用 `set CARGO_TARGET_DIR=target-win`（本地盘 clone 天然隔离） |
| dialog 等插件调用被拒 | 缺 capabilities | 已建 `src-tauri/capabilities/default.json`（core:default + dialog:default） |

## 待办（Windows 全功能前置）

- [x] `camera.rs` UVC 管线按平台分支：Windows 用 `mfvideosrc`，设备枚举走 gst DeviceMonitor + `device.api=mediafoundation` 过滤（2026-11-03）
- [x] VID/PID 探测 Windows 分支：解析 MF 符号链接 `\\?\usb#vid_..&pid_..`（gst 设备属性 device.path，免 SetupAPI）（2026-11-03）
- [ ] Win10/11 真机过一遍路线 B（装 GStreamer MSVC → 原生构建 → 相机/展台实拍）
- [ ] Windows 对焦/亮度对比度控制通道（KsControl/IAMCameraControl，Phase 6）
- [ ] Windows 热插拔事件（MF provider 无 hotplug；后续可试 WM_DEVICECHANGE / MFRegisterDeviceNotification）
