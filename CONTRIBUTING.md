# 参与贡献（Drafftink Camera）

本项目是以 GPL-3.0 发布的行为仿制实现：用开源技术栈重写视频展台 + 白板能力，向下兼容 Windows。提交 PR 前请先读完本文，尤其是许可红线与几何/拍照链路约定。

## 开发环境

- Rust stable，带 `rustfmt` 与 `clippy` 组件；Node.js 20+ 与 npm。
- Linux（Tauri 2 系统库）：`webkit2gtk4.1`、`javascriptcoregtk4.1`、`ayatana-appindicator3`、`librsvg2`、`patchelf`、`libxdo`、`libssl`、`libudev`（hidapi 需要）、`libv4l`。打 RPM 包还需要 `rpm`/`rpmbuild`；本机打包脚本见 `scripts/build.sh`、`scripts/build-deb.sh`。
- Windows：MSVC 工具链与 Windows SDK；UVC 采集、枚举、热插拔走 Media Foundation（`cameras` 0.3），控制通道走 HID；WebView2 使用 `downloadBootstrapper`（系统 Evergreen），不要改成 `offlineInstaller`（离线引导器体积会使安装包超过 200 MiB）；打 MSI 需要 WiX 3，打 NSIS 包需要 NSIS。
- 无硬件也能开发：`Null` backend 可直接启动；`DRAFFTINK_MOCK_CAM=1 npm run tauri dev` 可观察按钮与状态变化。

## 依赖方向与许可红线

- 项目以 **GPL-3.0** 发布。`src-tauri/src/handoff.rs` 的 `CaptureRef` 是按 wire 格式手写等价结构，契约真源在 `drafftink-contracts/src/capture.rs` 只作规格参考；**不得把 AGPL-3.0 的 contracts crate 加入 Cargo 依赖或直接链接**，也不要引入其他会把本项目传染为 AGPL 的库。
- `docs/` 下的分析文档只作为行为规格书。禁止复制 CVTE / 希沃源码、固件、闭源二进制（`TrapezoidAdjustFilter2`、`librectification.dll` 等）与私有字体、图标、资源文件；协议实现必须自研。
- 能力矩阵中 `verified: false` 的命令由 `src-tauri/src/hw/seewo_hid.rs` 的闸门拦截，真机验证前不得写入硬件；新增命令要同步矩阵与验证状态。
- 依赖方向：`src-tauri/`（Rust core + Tauri commands）为能力真源，`src-frontend/`（Vue 3）只通过 IPC 调用；前端不得直接访问 HID / v4l2 / Media Foundation。新能力一律先在 Rust 侧实现并测试，再暴露 `#[tauri::command]`。
- GStreamer 已退役（设计文档 v0.3 §19）：UVC 主链路在 `src-tauri/src/video/`，设备调用收敛在 `usb_backend.rs`；`src-tauri/src/capture/` 仅保留纯 Rust 彩条 / 图片源与几何变换。不要新增 GStreamer 依赖，也不要在 `capture/` 里复活旧采集链路。

## 几何与拍照链路

- 预览约定：前端 CSS 为 `scaleX(-1) rotate(θ)`（CSS 从右向左应用，即先旋转后镜像）；拍照落盘走 `apply_for_capture_full`，同为**先旋转后镜像**，必须保证「预览 = 照片」。
- `snapshot()`：从 `preview.latest` 取最新帧 → 按 `mirror`、`rotate_deg`、透视逆矩阵、降噪强度做统一变换 → PNG 编码及 240px base64 缩略图 → 写入 `app_data/snapshots/snap-<ts>-<n>.png`。几何参数改动必须同时核对预览画面与落盘照片。
- 透视校正：逆映射矩阵由前端计算后经 `set_perspective_matrix` 下发，Rust 侧不重复实现 DLT；GPU 与 CPU 必须使用同一个矩阵，采样语义对齐 `LINEAR` + `CLAMP_TO_EDGE`，避免提前量化引入偏差。
- 交接 drn：`video_capture_handoff` 把图片和 manifest 写进固定公共目录（Windows 为 `%LOCALAPPDATA%/drafftink-handoff`，Linux 为 `~/.local/share/drafftink-handoff`），返回 `drafftink://notes/import?ticket=<uuid>`；ticket 为 UUID v4，路径不接受前端传入。改动 wire 字段时须与 `drafftink-contracts` 的规格同步，但不引入其 crate。

## 验证命令（全部 release）

提交前逐条跑过；debug 结果不作为验收依据。camera 存在 20+ 条既存 warning，CI 的 clippy **不加** `-D warnings`，新增代码也不要再引入新 warning。

```bash
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --release
cargo test --manifest-path src-tauri/Cargo.toml --release
cd src-frontend && npm ci && npm run build
```

桌面打包（`cargo tauri build` / `npm run tauri -- build` 本身就是 release 档）：

```bash
cd src-frontend
npm run tauri -- build --bundles deb,rpm   # Linux，需安装 rpm 工具链
npm run tauri -- build --bundles msi,nsis  # Windows，需 WiX 与 NSIS
```

GitHub Actions 的 `verify` job 在 Ubuntu 24.04 上跑上述 release 检查与前端构建；推送 `v*` tag 时 `release` job 分别构建 Linux `deb`/`rpm` 与 Windows `msi`/`nsis`，上传 artifact 并发布 GitHub Release。

## PR 检查清单

- [ ] 变更说明写清楚动机与影响范围。
- [ ] release 的 fmt / clippy / test / 前端构建全部通过。
- [ ] 涉及几何、拍照或交接的改动，附预览与落盘结果对照截图。
- [ ] 新增硬件命令同步能力矩阵与 `verified` 状态，未验证命令仍被闸门拦截。
- [ ] 未引入 AGPL / 闭源依赖，未提交密钥、证书、安装包或生成的大文件。
- [ ] Windows（Media Foundation）与 Linux（v4l2）两侧影响已说明或已验证。

## Commit 约定

- 使用英文祈使句，建议 Conventional 前缀：`feat:`、`fix:`、`docs:`、`chore:`、`ci:`、`refactor:`、`test:`，例如 `Add perspective matrix IPC`、`Fix snapshot thumbnail size`。
- 一个 PR 只做一件事；不要混入无关的格式化或 lockfile 变更。
- Gitee CI 中提交信息含 `release:` 会触发流水线；GitHub 发版走 `v*` tag，tag 命名与版本号保持一致。
