"""生成 1024x1024 应用图标 PNG（无第三方依赖，stdlib only）。"""
import struct, zlib

W = H = 1024

def png_chunk(tag: bytes, data: bytes) -> bytes:
    return (struct.pack('>I', len(data)) + tag + data
            + struct.pack('>I', zlib.crc32(tag + data) & 0xFFFFFFFF))

def seg_dist(px, py, x1, y1, x2, y2):
    """点到线段距离"""
    dx, dy = x2 - x1, y2 - y1
    L2 = dx * dx + dy * dy
    if L2 == 0:
        return ((px - x1) ** 2 + (py - y1) ** 2) ** 0.5
    t = max(0.0, min(1.0, ((px - x1) * dx + (py - y1) * dy) / L2))
    return ((px - (x1 + t * dx)) ** 2 + (py - (y1 + t * dy)) ** 2) ** 0.5

rows = []
for y in range(H):
    row = bytearray([0])  # PNG filter type 0
    for x in range(W):
        # 默认背景：深蓝灰
        r, g, b = 30, 41, 59
        # 中央白板区域 + 天蓝描边
        in_board = 208 <= x < 816 and 300 <= y < 724
        in_frame = 196 <= x < 828 and 288 <= y < 736
        if in_board:
            r, g, b = 248, 250, 252
        elif in_frame:
            r, g, b = 56, 189, 248
        # 板顶两个挂扣
        if (312 <= x < 360 or 664 <= x < 712) and 240 <= y < 296:
            r, g, b = 56, 189, 248
        # 笔迹：两段粗线（模拟批注）
        d1 = seg_dist(x, y, 288, 620, 500, 420)
        d2 = seg_dist(x, y, 500, 420, 736, 600)
        if min(d1, d2) < 18:
            r, g, b = 239, 68, 68  # 红笔
        row += bytes((r, g, b))
    rows.append(bytes(row))

raw = b''.join(rows)
ihdr = struct.pack('>IIBBBBB', W, H, 8, 2, 0, 0, 0)
png = (b'\x89PNG\r\n\x1a\n'
       + png_chunk(b'IHDR', ihdr)
       + png_chunk(b'IDAT', zlib.compress(raw, 9))
       + png_chunk(b'IEND', b''))

with open('app-icon.png', 'wb') as f:
    f.write(png)
print(f'OK app-icon.png {len(png)} bytes')
