"""生成 Tauri 所需图标：各尺寸 PNG + 多尺寸 ICO（stdlib only）。

Windows ICO 帧格式：256px 用 PNG 帧（Vista+ 标准），小尺寸用 32bpp BMP 帧。
"""
import struct, zlib

BASE = 1024.0

def seg_dist(px, py, x1, y1, x2, y2):
    dx, dy = x2 - x1, y2 - y1
    L2 = dx * dx + dy * dy
    if L2 == 0:
        return ((px - x1) ** 2 + (py - y1) ** 2) ** 0.5
    t = max(0.0, min(1.0, ((px - x1) * dx + (py - y1) * dy) / L2))
    return ((px - (x1 + t * dx)) ** 2 + (py - (y1 + t * dy)) ** 2) ** 0.5

def render(s: int):
    """按 1024 基准坐标等比缩放渲染，返回 RGBA rows（Tauri 2 要求 RGBA PNG）。"""
    k = s / BASE
    bx0, by0, bx1, by1 = [round(v * k) for v in (208, 300, 816, 724)]
    fx0, fy0, fx1, fy1 = [round(v * k) for v in (196, 288, 828, 736)]
    h0a, h0b = round(312 * k), round(360 * k)
    h1a, h1b = round(664 * k), round(712 * k)
    hy0, hy1 = round(240 * k), round(296 * k)
    lw = max(2, round(18 * k))
    l1 = tuple(round(v * k) for v in (288, 620, 500, 420))
    l2 = tuple(round(v * k) for v in (500, 420, 736, 600))
    rows = []
    for y in range(s):
        row = bytearray([0])
        for x in range(s):
            r, g, b = 30, 41, 59
            if bx0 <= x < bx1 and by0 <= y < by1:
                r, g, b = 248, 250, 252
            elif fx0 <= x < fx1 and fy0 <= y < fy1:
                r, g, b = 56, 189, 248
            if ((h0a <= x < h0b or h1a <= x < h1b) and hy0 <= y < hy1):
                r, g, b = 56, 189, 248
            if min(seg_dist(x, y, *l1), seg_dist(x, y, *l2)) < lw:
                r, g, b = 239, 68, 68
            row += bytes((r, g, b, 255))
        rows.append(bytes(row))
    return rows

def make_png(s: int) -> bytes:
    def chunk(tag, data):
        return (struct.pack('>I', len(data)) + tag + data
                + struct.pack('>I', zlib.crc32(tag + data) & 0xFFFFFFFF))
    raw = b''.join(render(s))
    # 色彩类型 6 = RGBA（tauri::generate_context! 要求 RGBA 图标）
    ihdr = struct.pack('>IIBBBBB', s, s, 8, 6, 0, 0, 0)
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', ihdr)
            + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b''))

def bmp_frame(rows, s: int) -> bytes:
    """32bpp BMP 帧（ICO 内部）：BGRA 自底向上 + AND mask。"""
    and_stride = ((s + 31) // 32) * 4
    xor = bytearray()
    for y in range(s - 1, -1, -1):
        line = rows[y][1:]  # 去掉 filter 字节
        for x in range(s):
            r, g, b = line[4 * x], line[4 * x + 1], line[4 * x + 2]
            xor += bytes((b, g, r, 255))
    and_mask = bytes(and_stride * s)  # 全 0 = 不透明
    bih = struct.pack('<IiiHHIIiiII', 40, s, s * 2, 1, 32, 0,
                      len(xor) + len(and_mask), 0, 0, 0, 0)
    return bih + bytes(xor) + and_mask

def make_ico(sizes) -> bytes:
    frames = []
    entries = []
    offset = 6 + 16 * len(sizes)
    for s in sizes:
        if s >= 256:
            data = make_png(s)
        else:
            data = bmp_frame(render(s), s)
        entries.append(struct.pack('<BBBBHHII',
                                   0 if s >= 256 else s, 0 if s >= 256 else s,
                                   0, 0, 1, 32, len(data), offset))
        frames.append(data)
        offset += len(data)
    return struct.pack('<HHH', 0, 1, len(sizes)) + b''.join(entries) + b''.join(frames)

ICONS = 'src-tauri/icons'
for name, s in [('32x32.png', 32), ('128x128.png', 128), ('128x128@2x.png', 256),
                ('icon.png', 512), ('icon@2x.png', 1024), ('StoreLogo.png', 64),
                ('Square30x30Logo.png', 30), ('Square44x44Logo.png', 44),
                ('Square71x71Logo.png', 71), ('Square89x89Logo.png', 89),
                ('Square107x107Logo.png', 107), ('Square142x142Logo.png', 142),
                ('Square150x150Logo.png', 150), ('Square284x284Logo.png', 284),
                ('Square310x310Logo.png', 310)]:
    with open(f'{ICONS}/{name}', 'wb') as f:
        f.write(make_png(s))
    print('png', name)

with open(f'{ICONS}/icon.ico', 'wb') as f:
    f.write(make_ico([16, 24, 32, 48, 64, 128, 256]))
print('ico icon.ico')
