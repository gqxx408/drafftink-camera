"""
课堂留痕笔记包独立验收（Python zipfile + tomllib，不使用项目任何代码）。

验证：ZIP 结构/CRC、必需条目、TOML 索引自描述、时间线单调与坐标范围、
PNG 有效性、批注确实合成、无本机绝对路径泄露。
"""
import pathlib
import struct
import sys
import tomllib
import zipfile

P = pathlib.Path(
    r"C:\My-project\My-Project\My-project\drafftink-camera\.workbuddy\tmp\lesson-note-test.zip"
)

failed = []


def check(label, ok, detail=""):
    print(f"{'PASS' if ok else 'FAIL'}  {label}{'  → ' + detail if detail else ''}")
    if not ok:
        failed.append(label)


z = zipfile.ZipFile(P)
names = z.namelist()
print("=== 包内条目 ===")
for n in names:
    print(f"  {n}  ({len(z.read(n))} B)")

check("ZIP CRC 全部有效（zipfile.testzip）", z.testzip() is None)

required = [
    "manifest.toml", "strokes.toml", "README.txt",
    "board.png", "board-base.png", "annotation.png",
    "images/001.png", "images/002.png",
]
check("8 个必需条目齐全", all(n in names for n in required),
      "缺失: " + (", ".join(n for n in required if n not in names) or "无"))

m = tomllib.loads(z.read("manifest.toml").decode("utf-8"))
check("manifest schema 版本", m.get("schema") == "drafftink-lesson-note/1")
check("画布坐标基准已记录",
      m["canvas"]["width"] == 320 and m["canvas"]["height"] == 200,
      f"{m['canvas']['width']}x{m['canvas']['height']} {m['canvas']['coordinate_space']}")
check("几何状态随包保存",
      m["geometry"]["rotate_deg"] == 90
      and m["geometry"]["perspective"] is True
      and abs(m["geometry"]["denoise"] - 0.7) < 1e-6)
check("图片索引 2 条", len(m.get("images", [])) == 2)
check("board 索引指向合成图/底图/时间线",
      m["board"]["composed"] == "board.png"
      and m["board"]["base"] == "board-base.png"
      and m["board"]["strokes"] == "strokes.toml")

s = tomllib.loads(z.read("strokes.toml").decode("utf-8"))
check("笔迹 schema 版本", s.get("schema") == "drafftink-strokes/1")
check("笔迹条数与 manifest 一致",
      s["count"] == 3 == m["board"]["stroke_count"])
ts = [x["t_ms"] for x in s["stroke"]]
check("笔迹时间线单调不减", ts == sorted(ts), str(ts))
points_ok = True
for st in s["stroke"]:
    if len(st["points"]) != len(st["point_dt_ms"]):
        points_ok = False
    if st["point_dt_ms"][0] != 0:
        points_ok = False
    for x, y in st["points"]:
        if not (0 <= x <= m["canvas"]["width"] and 0 <= y <= m["canvas"]["height"]):
            points_ok = False
check("每笔 points 与 point_dt_ms 等长、dt 从 0 起、坐标在基准内", points_ok)
check("声明了 eraser 合成顺序（可正确回放擦除）",
      s.get("composite_order") == "pen-then-eraser-destination-out")

png_ok = True
for n in names:
    if n.endswith(".png"):
        d = z.read(n)
        if d[:8] != b"\x89PNG\r\n\x1a\n":
            png_ok = False
            continue
        w, h = struct.unpack(">II", d[16:24])
        print(f"  PNG {n}: {w}x{h}")
        if n.startswith("board") and (w, h) != (320, 200):
            png_ok = False  # 合成图必须与笔迹坐标 1:1
check("全部 PNG 头有效且 board 尺寸 = 坐标基准", png_ok)

check("批注确实合成进 board.png（与底图不同）",
      z.read("board.png") != z.read("board-base.png"))

leak = False
for n in ["manifest.toml", "strokes.toml", "README.txt"]:
    t = z.read(n).decode("utf-8")
    for bad in ["C:\\", "AppData", "William", "/home/", "Users\\"]:
        if bad in t:
            leak = True
            print(f"  !! {n} 含敏感路径片段: {bad}")
check("包内不含本机绝对路径/用户名（可直接发家长群）", not leak)

print(f"\n结果: {'全部通过' if not failed else str(len(failed)) + ' 项失败'}")
sys.exit(0 if not failed else 1)
