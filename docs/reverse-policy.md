# 逆向行为仿制政策（reverse-policy）

本项目是**行为仿制（behavior cloning）**，不是代码复制。

## 允许 / 禁止

| 允许 | 禁止 |
|------|------|
| 观察协议字节序列并自行实现 | 复制任何 CVTE/希沃源码片段 |
| 自行编写算法与 UI | 内置 `TrapezoidAdjustFilter2`、`librectification.dll` 等闭源二进制 |
| 自行生成标定数据 | 反编译固件 / 绕过授权 / 破解 DRM |
| 分发自研代码（GPL-3.0） | 内置希沃私有字体、图标、资源文件 |

## 立场

- `docs/` 下的分析文档来自对合法持有设备配套软件的静态行为分析，仅作为**行为规格书**使用。
- 所有协议实现（HID `AA BB CC`、无线 TCP `FE 00`、UVC 标准通道）均为本项目自行编写。
- 能力矩阵中 `verified: false` 的命令在真机验证前**绝不写入硬件**（见 `src-tauri/src/hw/seewo_hid.rs` 的闸门）。
- 项目以 GPL-3.0 发布。
