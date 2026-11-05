/**
 * frame-receiver.ts（设计文档 v0.2 §6/§10/§21 R7）
 *
 * 通过 Tauri Channel 接收 Rust 侧节流推送的 MJPEG 单帧，
 * createImageBitmap 解码后回调给 WebGL 背景层。
 *
 * 关键决策（§10）：Channel + Raw ArrayBuffer（~51 MB/s），
 * 不用 events、不用 base64、不用 JSON 数组。
 *
 * 背压策略（§21 R7 覆盖式单帧）：
 * - Rust 侧只发"最新一帧"且按 profile.fps 节流；
 * - 前端解码中再收到新帧直接丢弃（解码跟不上就丢，绝不排队堆积）。
 * - 连续 grayTimeoutMs 无帧 → onGray（前端灰屏判定，§14 Gray 态）。
 */

import { Channel, invoke } from "@tauri-apps/api/core";

export interface FrameMeta {
  /** 解码出的位图（ImageBitmap 或 <img>），消费方负责释放 */
  bitmap: ImageBitmap | HTMLImageElement;
}

export interface FrameReceiverOptions {
  /** 每个可显示帧回调（已按节流/背压过滤） */
  onFrame: (meta: FrameMeta) => void;
  /** 500ms 无帧（§10.2）→ 灰屏 + Reconnecting 展示 */
  onGray: () => void;
  /** 灰屏后恢复出帧 */
  onLive?: () => void;
  /** 无帧判定窗口，默认 500ms */
  grayTimeoutMs?: number;
}

export class FrameReceiver {
  private options: Required<Pick<FrameReceiverOptions, "grayTimeoutMs">> &
    FrameReceiverOptions;
  private lastFrameAt = 0;
  private watchdog: ReturnType<typeof setInterval> | null = null;
  private grayed = false;
  /** 背压闸：解码中丢弃新帧（覆盖式单帧，§21 R7） */
  private decoding = false;

  // ── 诊断计数器（每秒汇总一次，定位"卡顿/灰屏"瓶颈）──
  private recvCount = 0;
  private decodeCount = 0;
  private decodeTotalMs = 0;
  private decodeStart = 0;
  private decodePath = "?";
  private grayTrips = 0;
  private lastStatsAt = Date.now();
  private bytesLen = 0;

  constructor(options: FrameReceiverOptions) {
    this.options = { grayTimeoutMs: 500, ...options };
  }

  /** 向 Rust 注册通道并开始收帧。重复调用会先关闭旧看门狗。 */
  async open(): Promise<void> {
    this.close();
    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (jpeg) => this.handleFrame(jpeg);
    await invoke("video_open_channel", { channel });
    this.lastFrameAt = Date.now();
    this.lastStatsAt = Date.now();
    this.watchdog = setInterval(() => this.checkGray(), 200);
  }

  private handleFrame(raw: unknown): void {
    // 关键：只要"收到帧"就刷新存活时间，放在最前——即便因背压（上一位图仍在解码）
    // 直接丢弃本帧，也视为链路存活。否则解码较慢（如 WebView2 走 <img> 兜底）时，
    // 解码窗口内到达的帧全部不刷新 lastFrameAt，看门狗会误判"断流"→ 灰屏 ↔ 画面 闪烁。
    this.lastFrameAt = Date.now();
    this.recvCount += 1;

    // 背压：上一位图还在解码就直接丢弃本帧（§21 R7）
    if (this.decoding) return;
    this.decoding = true;
    this.decodeStart = performance.now();

    if (this.grayed) {
      this.grayed = false;
      this.options.onLive?.();
    }

    // 规整输入：Tauri 在部分版本/配置下把 Vec<u8> 序列化成 JSON 数字数组而非
    // 原始 ArrayBuffer（core.js 注释有误导）。统一规整成 Uint8Array，
    // 否则 new Blob([数字数组]) 会把整个数组当成文本 → 解码失败。
    // 注：≥1024 字节的帧走 fetch → 原始 ArrayBuffer（channel.rs 实测），
    // 本函数是防御性兜底，兼容所有路径。
    const bytes = this.toBytes(raw);
    if (!bytes) {
      this.logDecodeFailure(raw, new Error("无法识别的帧数据类型"));
      this.decoding = false;
      return;
    }
    this.bytesLen = bytes.length;
    const blob = new Blob([bytes], { type: "image/jpeg" });

    // 主路径：createImageBitmap（零 DOM、快）。
    // 兜底：部分 WebView2 对 createImageBitmap(blob) 报 "could not be decoded"，
    // 改用 <img> 原生解码（同一份字节，解码器更稳健）。
    createImageBitmap(blob)
      .then((bitmap) => {
        this.decodePath = "bitmap";
        this.recordDecode();
        this.deliver(bitmap);
        this.decoding = false;
      })
      .catch(() => {
        const url = URL.createObjectURL(blob);
        const img = new Image();
        img.onload = () => {
          this.decodePath = "img";
          this.recordDecode();
          this.deliver(img);
          URL.revokeObjectURL(url);
          this.decoding = false;
        };
        img.onerror = (e) => {
          this.logDecodeFailure(raw, e);
          URL.revokeObjectURL(url);
          this.decoding = false;
        };
        img.src = url;
      });
  }

  /** 记录一次成功解码（计数 + 累计耗时，供每秒统计）。 */
  private recordDecode(): void {
    this.decodeCount += 1;
    this.decodeTotalMs += performance.now() - this.decodeStart;
  }

  /** 把通道收到的帧数据规整为 Uint8Array（兼容 ArrayBuffer / Uint8Array / 数字数组）。 */
  private toBytes(raw: unknown): Uint8Array | null {
    if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
    if (raw instanceof Uint8Array) return raw;
    if (Array.isArray(raw)) return new Uint8Array(raw as number[]);
    const maybeView = raw as { buffer?: ArrayBuffer; byteOffset?: number; byteLength?: number };
    if (
      maybeView &&
      maybeView.buffer instanceof ArrayBuffer &&
      typeof maybeView.byteLength === "number"
    ) {
      return new Uint8Array(
        maybeView.buffer,
        maybeView.byteOffset ?? 0,
        maybeView.byteLength,
      );
    }
    return null;
  }

  /** 投递位图（灰屏期间到货则直接释放，不刷屏）。 */
  private deliver(bitmap: ImageBitmap | HTMLImageElement): void {
    if (!this.grayed) this.options.onFrame({ bitmap });
    else if (typeof (bitmap as ImageBitmap).close === "function") {
      (bitmap as ImageBitmap).close();
    }
  }

  /** 诊断：打印收到的真实数据与文件头（FF D8 FF 才是合法 JPEG 起点）。 */
  private logDecodeFailure(raw: unknown, err: unknown): void {
    const data = raw as unknown as {
      byteLength?: number;
      buffer?: ArrayBuffer;
      byteOffset?: number;
    };
    let info = `type=${typeof raw}`;
    try {
      let ab: ArrayBuffer | null = null;
      if (raw instanceof ArrayBuffer) {
        ab = raw;
      } else if (
        typeof data.byteLength === "number" &&
        data.buffer instanceof ArrayBuffer
      ) {
        ab = data.buffer.slice(
          data.byteOffset ?? 0,
          (data.byteOffset ?? 0) + data.byteLength,
        );
      }
      if (ab) {
        info += `,len=${ab.byteLength}`;
        const head = new Uint8Array(ab.slice(0, 8));
        info += `,head=[${Array.from(head)
          .map((b) => b.toString(16).padStart(2, "0"))
          .join(" ")}]`;
      } else {
        try {
          info += `,preview=${JSON.stringify(raw).slice(0, 120)}`;
        } catch {
          info += ",preview=<unstringifiable>";
        }
      }
    } catch (e) {
      info += `,inspectErr=${String(e)}`;
    }
    console.warn(`[frame-receiver] JPEG 解码失败 ${info}`, err);
  }

  private checkGray(): void {
    // 每秒汇总一次诊断（即便处于灰屏也持续打印，便于看出断流频率）
    this.logStats();

    if (this.grayed) return;
    if (Date.now() - this.lastFrameAt > this.options.grayTimeoutMs) {
      this.grayed = true;
      this.grayTrips += 1;
      this.options.onGray();
    }
  }

  /** 每秒打印收帧率 / 解码率 / 平均解码耗时 / 解码路径 / 灰屏次数 / 末帧字节。 */
  private logStats(): void {
    const now = Date.now();
    const dt = (now - this.lastStatsAt) / 1000;
    if (dt < 1) return;
    const recvRate = this.recvCount / dt;
    const decodeRate = this.decodeCount / dt;
    const avgDecode = this.decodeCount > 0 ? this.decodeTotalMs / this.decodeCount : 0;
    console.warn(
      `[frame-receiver] 统计 收帧=${recvRate.toFixed(1)}/s 解码=${decodeRate.toFixed(
        1,
      )}/s 平均解码=${avgDecode.toFixed(1)}ms 路径=${this.decodePath} 灰屏次数=${this.grayTrips} 末帧字节=${this.bytesLen}`,
    );
    this.recvCount = 0;
    this.decodeCount = 0;
    this.decodeTotalMs = 0;
    this.lastStatsAt = now;
  }

  /** 停止看门狗并解除回调。Rust 侧引擎由 video_stop 控制。 */
  close(): void {
    if (this.watchdog !== null) {
      clearInterval(this.watchdog);
      this.watchdog = null;
    }
  }

  get isGray(): boolean {
    return this.grayed;
  }
}
