# Drafftink Whiteboard

> 开源视频展台 + 白板。用开源技术栈在 Linux 上重写希沃大屏的闭源展台/白板软件链，并向下兼容 Windows。
> 技术栈：Rust + Tauri 2 + Vue 3 + Vite（目标平台见 `docs/希沃视频展台开源白板-完整开发文档.md` §11）

## 合规声明（必须阅读）

本项目基于对合法持有设备配套软件的**功能观察与协议分析，自行实现全部代码**。
不包含、不复制、不内置任何 CVTE / 希沃的闭源代码、固件、二进制组件或资源文件。
协议数据仅用于互操作目的。标定数据与配置模板均为自行生成。
项目以 **GPL-3.0** 发布，详见 `docs/reverse-policy.md`。

## 开发

```bash
# 后端（根目录）
cargo test          # 单元测试（trait 调用记录 / JSON 加载 / 未验证命令拦截）
cargo clippy

# 前端
cd src-frontend
npm install
npm run dev         # Vite dev server (5173)

# 桌面应用（无硬件可启动，Null backend）
cd src-frontend && npm run tauri dev

# Mock 展台联调（前端能看到按钮状态变化）
DRAFFTINK_MOCK_CAM=1 npm run tauri dev
```

## 结构

```
src-tauri/          Rust 后端
  src/hw/           DocCamera trait + Null/Mock backend + HID 协议层
  src/capability/   能力矩阵（JSON 数据驱动，拒绝型号子类爆炸）
  src/capture/      视频源抽象（UVC / TestPattern / MockFrame）
  protocols/        capability.json 能力矩阵
src-frontend/       Vue 3 + Vite（白板画布 + 展台面板）
scripts/            图标生成等工具脚本
docs/               逆向分析文档（行为规格书）
```
