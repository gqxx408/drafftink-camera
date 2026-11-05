# 真机联调清单（希沃视频展台 × WSL Fedora 44）

> 前置状态：Phase 5a 已完成 SeewoUsbCamera（hidapi）接线；HID 命令在 `capability.json` 中**全部 `verified: false`**——这是设计红线，真机逐条确认后才置 `true`。
> 本清单覆盖：Windows→WSL 设备附着 → 硬件侦察 → 视频通路验证 → HID 闸门验证 → 验收打勾。

---

## 0. 合规提醒（不可跳过）

- 全程**行为观察**，不反编译固件、不抓私有固件包。
- 每条 HID 命令置 `verified: true` 前，必须在真机上亲眼确认**字节序列 → 硬件行为**一一对应。
- 修改 `capability.json` 的 `verified` 字段 = 修改安全边界，需要双人复核。

---

## 1. 把展台 USB 附着进 WSL（usbipd-win）

Windows 侧（管理员 PowerShell）：

```powershell
winget install usbipd            # 若未安装
usbipd list                      # 找到希沃展台（VID 1FF7），记下 BUSID（如 2-3）
usbipd bind --hardware-id <BUSID>       # 首次需 bind
usbipd attach --wsl --hardware-id <BUSID>
```

WSL 侧确认：

```bash
lsusb | grep -i 1ff7             # 应看到 1ff7:00a1（SC13）等
ls /dev/video*                   # UVC 视频接口
ls /dev/hidraw*                  # HID 控制接口
```

> 注意：展台通常有**多个 USB 接口**（视频 + HID + 可能的音频）。
> `usbipd attach` 默认附着整个设备，视频与 HID 一起进来。
> 拔插后需要重新 attach；验证热插拔时故意做几次。

---

## 2. 硬件侦察（第一件事）

```bash
# UVC 能力（视频通道）
v4l2-ctl --list-devices
v4l2-ctl -d /dev/video0 --list-formats-ext    # 支持 MJPEG? YUYV? 分辨率/帧率组合
v4l2-ctl -d /dev/video0 --list-ctrls          # 亮度/对比度/对焦可控项（Phase 5b 依据）

# HID 能力（控制通道）
lsusb -v -d 1ff7: | head -60                  # 接口类型：HID? vendor-specific?
ls -l /sys/class/hidraw/hidraw*/device/../    # 确认 hidraw 归属同一 USB 设备
cat /sys/class/video4linux/video0/device/../idVendor   # sysfs 探测路径复核
```

把输出记录到 `docs/hardware/<型号>/`（文档 §2.2 的硬件档案要求）。

---

## 3. 视频通路验证（不碰 HID）

1. 启动应用（WSL：`cargo run` 或 `cargo tauri dev`，需 X/Wayland 转发或桌面会话）
2. 面板相机下拉应出现展台（名称含希沃型号或 VID:PID）
3. 选中 → 预览出真实画面；`previewMeta` 显示实际分辨率/帧率
4. 切"文本/动态/拍照"三模式：
   - 支持目标分辨率 → 画面按 profile 切换
   - 不支持 → 日志出现"回退原生分辨率"，预览不中断
5. 拍照 → `app_data_dir/snapshots/` 落盘 PNG，与预览一致（镜像/旋转生效）
6. 拔掉 USB → 预览停止且**应用不崩**；重新 attach → 相机列表自动刷新（热插拔）

---

## 4. HID 闸门验证（补光灯，核心）

当前状态：`SC13.light_on/light_off` 均 `verified: false`。

### 4.1 闸门生效验证（不改代码，先跑）

1. 启动应用，日志应出现：
   `[seewo] 已连接希沃展台 SC13（… 2 条 HID 命令，其中 verified 0 条）`
2. 面板点"补光 开" → toast 提示"命令尚未在真机验证，已安全拦截"，
   日志出现 `[hid-gate] 拦截未验证命令 'light_on'…只记日志，不写 USB`
3. **灯不亮** = 闸门工作正常 ✓

### 4.2 字节序列真机确认（逐条）

1. 用观察工具确认官方软件发什么（可选但推荐）：
   - `usbmon` + Wireshark 抓 USB 流量（操作官方软件开灯/关灯）
   - 或逻辑分析仪 / USBPcap（Windows 侧抓官方软件）
2. 把抓到的帧与 `capability.json` 中 `bytes_hex` 比对：
   - 一致 → 该条置 `"verified": true`
   - 不一致 → **修正 bytes_hex 再置 true**（文档样本可能因固件版本有差）
3. 每置一条，重启应用 → 点补光 → 灯应物理亮/灭
4. hidapi report id 问题排查（若写入无反应）：
   - 尝试去掉 `seewo_camera.rs::write_cmd` 里的 `0x00` 前缀
   - 或确认设备是 interrupt OUT 端点而非 feature report（决定 hidapi write vs send_feature_report）

### 4.3 verified 置位检查表

| 命令 | bytes_hex（逆向样本） | 抓包结果 | verified 置位 | 真机行为 |
|------|----------------------|---------|--------------|---------|
| SC13.light_on | `AA BB CC 02 02 02 00 01` | ☐ | ☐ | ☐ 灯亮 |
| SC13.light_off | `AA BB CC 02 02 02 00 00` | ☐ | ☐ | ☐ 灯灭 |

> 补充观察点（文档 §1.2）：SC13 是三档 PWM（25/50/100），
> 若灯有档位概念，需补抓档位帧并把 `light` 能力升级为带档位命令。

---

## 5. 验收清单（全勾才算 Phase 5a 闭环）

- [ ] `lsusb` 认到 VID 1FF7，应用启动日志出现"已连接希沃展台 <型号>"
- [ ] 面板徽标显示"希沃展台（HID 已连接）"+ 型号徽标
- [ ] 预览出真实画面（UVC/gst 通路），模式切换正常，降级路径正常
- [ ] 拍照落盘 PNG 与预览一致
- [ ] 闸门拦截 `verified: false` 命令，灯不亮、日志留痕
- [ ] 抓包比对完成，至少 `light_on/light_off` 置 verified:true 后灯受控
- [ ] 拔插 USB：预览停止不崩，重新插入列表自动刷新
- [ ] 长会话（≥30min）无 COM/句柄泄漏征兆（Rust 所有权应天然免疫，验证确认）
- [ ] `cargo test` 全绿（闸门回归测试在内）

---

## 6. 已知边界（当前代码诚实声明）

| 能力 | 状态 |
|------|------|
| 补光灯（HID，verified 后） | ✅ 已接线，待真机确认字节 |
| 视频预览（UVC→gst→appsink→MJPEG 流/事件） | ✅ 已接线 |
| 模式分辨率（caps 协商） | ✅ 已接线，组合支持度待真机确认 |
| UVC 亮度/对比度（v4l2 ctrl，文档 §1.3） | ⬜ Phase 5b |
| UVC 手动对焦（v4l2 ctrl） | ⬜ Phase 5b |
| 无线展台 TCP（`FE 00` + CRC16，文档 §1.4） | ⬜ 未接线 |
| 硬件 still pin 拍照 | ⬜ 预览帧拍照已够用 |
| 热插拔自动重连（当前只刷新列表） | ⬜ 观察项 |
