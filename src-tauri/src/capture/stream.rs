//! 本地预览流服务（Phase 4，零 IPC 路径）。
//!
//! `127.0.0.1` 随机端口的 std::net TCP 服务，直接消费 `latest` 帧槽：
//! - `GET /mjpeg`：`multipart/x-mixed-replace` MJPEG 流，`<img src>` 原生连续渲染
//! - `GET /frame`：单帧 JPEG（`Cache-Control: no-store`），兜底/抓帧用
//!
//! 相比"PNG -> base64 -> IPC 事件"路径：无 base64 膨胀、无 IPC 序列化开销，
//! 合成源与 UVC 源通用。PipeWire/WebRTC 真零拷贝 <video> 为后续终态。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::capture::frame::RgbFrame;
use crate::error::HardwareError;

const BOUNDARY: &str = "drafftink-frame";
const JPEG_QUALITY: u8 = 80;

/// RGB -> JPEG（流服务专用路径，不走 PNG）。
fn encode_jpeg(frame: &RgbFrame) -> Result<Vec<u8>, HardwareError> {
    use image::{ExtendedColorType, ImageEncoder};
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .write_image(
            &frame.data,
            frame.width,
            frame.height,
            ExtendedColorType::Rgb8,
        )
        .map_err(|e| HardwareError::Io(format!("JPEG 编码失败: {e}")))?;
    Ok(jpeg)
}

/// 预览流服务器：随预览启停，端口暴露给前端拼 `http://127.0.0.1:{port}/mjpeg`。
#[derive(Debug)]
pub struct StreamServer {
    port: Option<u16>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    fps: u32,
}

impl Default for StreamServer {
    fn default() -> Self {
        Self {
            port: None,
            stop: Arc::new(AtomicBool::new(false)),
            accept_thread: None,
            fps: 15,
        }
    }
}

impl StreamServer {
    /// 绑定随机端口并开始 accept。`latest` 由预览引擎持续写入。
    pub fn start(latest: Arc<Mutex<Option<RgbFrame>>>, fps: u32) -> Result<Self, HardwareError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| HardwareError::Io(format!("流服务端口绑定失败: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| HardwareError::Io(format!("流服务地址获取失败: {e}")))?
            .port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let period = Duration::from_millis((1000 / fps.max(1)) as u64);
        // 非阻塞 accept + 轮询停止标志：std 无法主动关闭阻塞中的 listener
        listener
            .set_nonblocking(true)
            .map_err(|e| HardwareError::Io(format!("流服务设置失败: {e}")))?;
        let thread = std::thread::Builder::new()
            .name("preview-stream-accept".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _addr)) => spawn_connection_thread(
                            stream,
                            latest.clone(),
                            period,
                            stop_flag.clone(),
                        ),
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(120))
                        }
                        Err(e) => log::warn!("[stream] accept 失败: {e}"),
                    }
                }
                log::info!("[stream] accept 线程退出");
            })
            .map_err(|e| HardwareError::Io(format!("流服务线程启动失败: {e}")))?;
        log::info!("[stream] 预览流服务已启动 http://127.0.0.1:{port}/mjpeg");
        Ok(Self {
            port: Some(port),
            stop,
            accept_thread: Some(thread),
            fps,
        })
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// 停机（幂等）：置停止标志并回收 accept 线程。
    pub fn shutdown(&mut self) {
        self.port = None;
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.accept_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for StreamServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_connection_thread(
    mut stream: TcpStream,
    latest: Arc<Mutex<Option<RgbFrame>>>,
    period: Duration,
    stop: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("preview-stream-conn".into())
        .spawn(move || {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let Some(path) = read_request_path(&mut stream) else {
                return;
            };
            match path.as_str() {
                "/mjpeg" => serve_mjpeg(&mut stream, &latest, period, &stop),
                "/frame" => serve_frame(&mut stream, &latest),
                _ => {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
}

/// 只解析请求行：`GET /path HTTP/1.1`（读到空行即止，忽略头部）。
fn read_request_path(stream: &mut TcpStream) -> Option<String> {
    let mut buf = [0u8; 1024];
    let mut head = Vec::new();
    while head.len() < buf.len() {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        head.extend_from_slice(&buf[..n]);
        if head.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&head);
    let line = head.lines().next()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?;
    if method != "GET" {
        return None;
    }
    let path = parts.next()?;
    Some(path.split('?').next().unwrap_or(path).to_string())
}

fn serve_mjpeg(
    stream: &mut TcpStream,
    latest: &Arc<Mutex<Option<RgbFrame>>>,
    period: Duration,
    stop: &Arc<AtomicBool>,
) {
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary={BOUNDARY}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }
    let t0 = Instant::now();
    let mut last_seq: u64 = u64::MAX;
    let mut sent: u64 = 0;
    // 停止条件：全局停机 / 客户端断开（写失败）。帧未更新时节流等待。
    while !stop.load(Ordering::Relaxed) {
        let frame = latest.lock().ok().and_then(|l| l.clone());
        let Some(frame) = frame else {
            std::thread::sleep(period);
            continue;
        };
        if frame.seq != last_seq {
            last_seq = frame.seq;
            let Ok(jpeg) = encode_jpeg(&frame) else {
                std::thread::sleep(period);
                continue;
            };
            let part = format!(
                "--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                jpeg.len()
            );
            if stream.write_all(part.as_bytes()).is_err()
                || stream.write_all(&jpeg).is_err()
                || stream.write_all(b"\r\n").is_err()
            {
                log::info!("[stream] 客户端断开（共 {sent} 帧）");
                return;
            }
            sent += 1;
        }
        std::thread::sleep(period.min(Duration::from_millis(8)));
    }
    log::info!(
        "[stream] 服务停机，连接结束（存活 {}ms）",
        t0.elapsed().as_millis()
    );
}

fn serve_frame(stream: &mut TcpStream, latest: &Arc<Mutex<Option<RgbFrame>>>) {
    let frame = latest.lock().ok().and_then(|l| l.clone());
    let Some(frame) = frame else {
        let _ = stream.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let Ok(jpeg) = encode_jpeg(&frame) else {
        let _ = stream.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        jpeg.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&jpeg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn test_frame(seq: u64) -> RgbFrame {
        RgbFrame::new(8, 6, vec![64; 8 * 6 * 3], seq, 0).unwrap()
    }

    #[test]
    fn jpeg_encode_produces_valid_jpeg() {
        // 渐变帧 -> JPEG：魔数 FFD8 + 非空输出
        let mut data = Vec::with_capacity(64 * 48 * 3);
        for y in 0..48u32 {
            for x in 0..64u32 {
                data.extend_from_slice(&[(x * 4) as u8, (y * 5) as u8, 128]);
            }
        }
        let f = RgbFrame::new(64, 48, data, 0, 0).unwrap();
        let jpeg = encode_jpeg(&f).unwrap();
        assert!(jpeg.len() > 100, "JPEG 输出不应过小");
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "应为 JPEG 魔数");
    }

    #[test]
    fn server_serves_single_frame() {
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(Some(test_frame(1))));
        let server = StreamServer::start(latest, 30).unwrap();
        let port = server.port().unwrap();
        let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
        conn.write_all(b"GET /frame HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut buf = Vec::new();
        let _ = conn.read_to_end(&mut buf);
        let head = String::from_utf8_lossy(&buf[..buf.len().min(200)]).to_string();
        assert!(head.starts_with("HTTP/1.1 200 OK"), "got: {head}");
        assert!(head.contains("image/jpeg"));
        // JPEG 魔数 FFD8 在响应体内
        assert!(
            buf.windows(2).any(|w| w == [0xFF, 0xD8]),
            "应为 JPEG 字节流"
        );
    }

    #[test]
    fn server_mjpeg_headers_and_stream() {
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(Some(test_frame(1))));
        let server = StreamServer::start(latest, 30).unwrap();
        let port = server.port().unwrap();
        let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
        conn.write_all(b"GET /mjpeg HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut buf = vec![0u8; 600];
        let n = conn.read(&mut buf).unwrap_or(0);
        let head = String::from_utf8_lossy(&buf[..n]);
        assert!(head.contains("multipart/x-mixed-replace"), "got: {head}");
        assert!(head.contains(BOUNDARY));
    }

    #[test]
    fn server_unknown_path_404_and_stop() {
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(None));
        let mut server = StreamServer::start(latest, 30).unwrap();
        let port = server.port().unwrap();
        let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
        conn.write_all(b"GET /nope HTTP/1.1\r\n\r\n").unwrap();
        let mut buf = String::new();
        let _ = conn.read_to_string(&mut buf);
        assert!(buf.starts_with("HTTP/1.1 404"));
        // 停机后端口失效（Drop join 不悬挂）
        server.shutdown();
        assert!(server.port().is_none());
    }

    #[test]
    fn server_empty_latest_replies_503() {
        let latest: Arc<Mutex<Option<RgbFrame>>> = Arc::new(Mutex::new(None));
        let server = StreamServer::start(latest, 30).unwrap();
        let port = server.port().unwrap();
        let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
        conn.write_all(b"GET /frame HTTP/1.1\r\n\r\n").unwrap();
        let mut buf = String::new();
        let _ = conn.read_to_string(&mut buf);
        assert!(buf.starts_with("HTTP/1.1 503"));
    }
}
