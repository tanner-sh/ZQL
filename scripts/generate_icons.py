#!/usr/bin/env python3
"""生成 ZQL 全平台产品图标资产（SVG / PNG / macOS .icns / Windows .ico）。

设计体系（方案 1 · 经典三层数据库 + Z 徽章）：
- 颜色严格对齐 crates/zql-ui-shell/src/theme.rs：
  - 主品牌钴蓝：#2769D3（浅色 primary）与 #69A1FF（深色 primary）
  - 曜石深蓝：#0B1B38 / #162542 / #0A1324
  - 高对比纯白与冰蓝层次：#FFFFFF / #E4F0FF / #8EC0FF
- 图形语义：
  - 外壳：macOS HIG 连续曲率超椭圆钴蓝底壳
  - 主体：雕塑感三层立体数据库圆柱栈（顶盘高光环 + 左侧层级状态节点），一眼传达数据库工作台定位
  - 徽章：右下角曜石深蓝超椭圆 Z 棱标，强化 ZQL 品牌识别

运行方式（跨平台支持 macOS / Linux / Windows，需已安装 Chrome/Chromium 或通过 --chrome 指定）：
    python3 scripts/generate_icons.py
"""

from __future__ import annotations

import argparse
import math
import os
import shutil
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = REPO_ROOT / "assets" / "icons"


def squircle_path(cx: float, cy: float, half_size: float, n: float = 4.8, steps: int = 320) -> str:
    """生成 Apple HIG 连续曲率超椭圆 SVG 路径。"""
    pts = []
    for i in range(steps):
        t = 2.0 * math.pi * i / steps
        ct, st = math.cos(t), math.sin(t)
        x = cx + half_size * (1.0 if ct >= 0 else -1.0) * (abs(ct) ** (2.0 / n))
        y = cy + half_size * (1.0 if st >= 0 else -1.0) * (abs(st) ** (2.0 / n))
        pts.append((x, y))
    return "M " + " L ".join(f"{x:.2f} {y:.2f}" for x, y in pts) + " Z"


def rounded_polygon_path(points: list[tuple[float, float]], radii: list[float] | float) -> str:
    """将闭合多边形按每顶点半径转为平滑二次贝塞尔圆角路径。"""
    count = len(points)
    segs = []
    for i in range(count):
        p_prev = points[(i - 1) % count]
        p_curr = points[i]
        p_next = points[(i + 1) % count]
        r = radii[i] if isinstance(radii, (list, tuple)) else radii
        v1 = (p_prev[0] - p_curr[0], p_prev[1] - p_curr[1])
        v2 = (p_next[0] - p_curr[0], p_next[1] - p_curr[1])
        l1 = math.hypot(*v1)
        l2 = math.hypot(*v2)
        u1 = (v1[0] / l1, v1[1] / l1)
        u2 = (v2[0] / l2, v2[1] / l2)
        d = min(r, l1 * 0.45, l2 * 0.45)
        a = (p_curr[0] + u1[0] * d, p_curr[1] + u1[1] * d)
        b = (p_curr[0] + u2[0] * d, p_curr[1] + u2[1] * d)
        segs.append((a, p_curr, b))
    parts = [f"M {segs[0][0][0]:.2f} {segs[0][0][1]:.2f}"]
    for i, (a, ctrl, b) in enumerate(segs):
        if i > 0:
            parts.append(f"L {a[0]:.2f} {a[1]:.2f}")
        parts.append(f"Q {ctrl[0]:.2f} {ctrl[1]:.2f} {b[0]:.2f} {b[1]:.2f}")
    parts.append("Z")
    return " ".join(parts)


def make_z_path(
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    rail_h: float,
    corner_r: float = 6.0,
    inner_r: float = 3.0,
) -> str:
    """构建外角零凸起、斜梁光学等宽的几何 Z 路径。"""
    width = x1 - x0
    dy_mid = (y1 - rail_h) - (y0 + rail_h)
    target_perp = rail_h * 0.96
    lo, hi = rail_h, width * 0.65
    for _ in range(48):
        mid = (lo + hi) * 0.5
        perp = mid * dy_mid / math.hypot(width - mid, dy_mid)
        if perp < target_perp:
            lo = mid
        else:
            hi = mid
    hw = (lo + hi) * 0.5
    pts = [
        (x0, y0),
        (x1, y0),
        (x1, y0 + rail_h),
        (x0 + hw, y1 - rail_h),
        (x1, y1 - rail_h),
        (x1, y1),
        (x0, y1),
        (x0, y1 - rail_h),
        (x1 - hw, y0 + rail_h),
        (x0, y0 + rail_h),
    ]
    radii = [
        corner_r,
        corner_r,
        corner_r * 0.8,
        inner_r,
        corner_r,
        corner_r,
        corner_r,
        corner_r * 0.8,
        inner_r,
        corner_r,
    ]
    return rounded_polygon_path(pts, radii)


def db_band_path(cx: float, rx: float, ry: float, y_top: float, y_bot: float) -> str:
    """生成三层数据库圆柱中单个弧带切片的 SVG 路径。"""
    x_left, x_right = cx - rx, cx + rx
    return (
        f"M {x_left:.2f} {y_top:.2f} "
        f"A {rx:.2f} {ry:.2f} 0 0 0 {x_right:.2f} {y_top:.2f} "
        f"L {x_right:.2f} {y_bot:.2f} "
        f"A {rx:.2f} {ry:.2f} 0 0 1 {x_left:.2f} {y_bot:.2f} Z"
    )


def build_app_icon_svg(full_bleed: bool = False) -> str:
    """生成全彩主应用图标（full_bleed=False 带 macOS HIG 留白与阴影；True 为满幅 UI 品牌标）。"""
    if full_bleed:
        scale = 496.0 / 412.0
        outer_r = 496.0
        inner_rim_r = 486.0
        shadow_attr = ""
        rim_w = 8.0
    else:
        scale = 1.0
        outer_r = 412.0
        inner_rim_r = 404.0
        shadow_attr = ' filter="url(#appShadow)"'
        rim_w = 6.5

    def sx(val: float) -> float:
        return 512.0 + (val - 512.0) * scale

    sq = squircle_path(512.0, 512.0, outer_r, n=4.8)
    sq_rim = squircle_path(512.0, 512.0, inner_rim_r, n=4.8)

    # 三层雕塑数据库圆柱坐标（相对 1024 画布中心等比缩放）
    cx = sx(486.0)
    rx = 212.0 * scale
    ry = 68.0 * scale
    b1 = db_band_path(cx, rx, ry, sx(318.0), sx(422.0))
    b2 = db_band_path(cx, rx, ry, sx(456.0), sx(560.0))
    b3 = db_band_path(cx, rx, ry, sx(594.0), sx(698.0))

    # 右下角曜石 Z 徽章
    bx, by = sx(676.0), sx(668.0)
    br = 126.0 * scale
    badge_sq = squircle_path(bx, by, br, n=4.2, steps=180)
    z_half_w = 62.0 * scale
    z_half_h = 60.0 * scale
    z_in_badge = make_z_path(
        bx - z_half_w,
        by - z_half_h,
        bx + z_half_w,
        by + z_half_h,
        rail_h=27.0 * scale,
        corner_r=6.0 * scale,
        inner_r=3.0 * scale,
    )

    dot_x = cx - rx + 46.0 * scale
    dot_r = 11.0 * scale

    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">
  <defs>
    <linearGradient id="bgCobalt" x1="14%" y1="6%" x2="88%" y2="96%">
      <stop offset="0%" stop-color="#347AE8"/>
      <stop offset="46%" stop-color="#2057BC"/>
      <stop offset="100%" stop-color="#0B1B38"/>
    </linearGradient>
    <radialGradient id="topKey" cx="26%" cy="14%" r="66%">
      <stop offset="0%" stop-color="#7EB6FF" stop-opacity="0.38"/>
      <stop offset="55%" stop-color="#2769D3" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="#0B0F15" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="outerRim" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#CCE1FF" stop-opacity="0.58"/>
      <stop offset="28%" stop-color="#69A1FF" stop-opacity="0.16"/>
      <stop offset="78%" stop-color="#091326" stop-opacity="0.12"/>
      <stop offset="100%" stop-color="#69A1FF" stop-opacity="0.24"/>
    </linearGradient>
    <linearGradient id="cylCap" x1="15%" y1="0%" x2="85%" y2="100%">
      <stop offset="0%" stop-color="#FFFFFF"/>
      <stop offset="55%" stop-color="#E4F0FF"/>
      <stop offset="100%" stop-color="#B9D5FF"/>
    </linearGradient>
    <linearGradient id="cylBand1" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#C8DEFF"/>
      <stop offset="28%" stop-color="#FFFFFF"/>
      <stop offset="72%" stop-color="#E6F0FF"/>
      <stop offset="100%" stop-color="#A6C8FA"/>
    </linearGradient>
    <linearGradient id="cylBand2" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#9BC5FF"/>
      <stop offset="30%" stop-color="#E4F0FF"/>
      <stop offset="72%" stop-color="#C8E0FF"/>
      <stop offset="100%" stop-color="#7BB0FA"/>
    </linearGradient>
    <linearGradient id="cylBand3" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#7CB2FF"/>
      <stop offset="30%" stop-color="#C5DEFF"/>
      <stop offset="72%" stop-color="#9EC7FF"/>
      <stop offset="100%" stop-color="#5695F5"/>
    </linearGradient>
    <linearGradient id="darkBadge" x1="10%" y1="0%" x2="90%" y2="100%">
      <stop offset="0%" stop-color="#162542"/>
      <stop offset="100%" stop-color="#0A1324"/>
    </linearGradient>
    <filter id="appShadow" x="-12%" y="-10%" width="124%" height="128%">
      <feDropShadow dx="0" dy="22" stdDeviation="24" flood-color="#040914" flood-opacity="0.34"/>
      <feDropShadow dx="0" dy="4" stdDeviation="6" flood-color="#040914" flood-opacity="0.22"/>
    </filter>
    <filter id="objShadow" x="-18%" y="-18%" width="136%" height="138%">
      <feDropShadow dx="0" dy="16" stdDeviation="18" flood-color="#050E22" flood-opacity="0.46"/>
      <feDropShadow dx="0" dy="3" stdDeviation="4" flood-color="#050E22" flood-opacity="0.24"/>
    </filter>
    <filter id="badgeShadow" x="-25%" y="-25%" width="150%" height="150%">
      <feDropShadow dx="0" dy="12" stdDeviation="14" flood-color="#030A18" flood-opacity="0.56"/>
    </filter>
    <clipPath id="sqClip"><path d="{sq}"/></clipPath>
  </defs>

  <g{shadow_attr}>
    <path d="{sq}" fill="url(#bgCobalt)"/>
  </g>
  <g clip-path="url(#sqClip)">
    <rect x="0" y="0" width="1024" height="1024" fill="url(#topKey)"/>
    <path d="{sq_rim}" fill="none" stroke="url(#outerRim)" stroke-width="{rim_w}"/>
  </g>

  <g filter="url(#objShadow)">
    <path d="{b3}" fill="url(#cylBand3)"/>
    <path d="{b2}" fill="url(#cylBand2)"/>
    <path d="{b1}" fill="url(#cylBand1)"/>
    <ellipse cx="{cx:.2f}" cy="{sx(304.0):.2f}" rx="{rx:.2f}" ry="{ry:.2f}" fill="url(#cylCap)"/>
    <ellipse cx="{cx:.2f}" cy="{sx(304.0):.2f}" rx="{rx - 22.0 * scale:.2f}" ry="{ry - 11.0 * scale:.2f}" fill="none" stroke="#2769D3" stroke-opacity="0.20" stroke-width="{4.0 * scale:.2f}"/>
    <circle cx="{dot_x:.2f}" cy="{sx(402.0):.2f}" r="{dot_r:.2f}" fill="#2769D3" fill-opacity="0.55"/>
    <circle cx="{dot_x:.2f}" cy="{sx(540.0):.2f}" r="{dot_r:.2f}" fill="#174494" fill-opacity="0.60"/>
    <circle cx="{dot_x:.2f}" cy="{sx(678.0):.2f}" r="{dot_r:.2f}" fill="#0F2C63" fill-opacity="0.65"/>
  </g>

  <g filter="url(#badgeShadow)">
    <path d="{badge_sq}" fill="url(#darkBadge)" stroke="#8EC0FF" stroke-opacity="0.72" stroke-width="{6.0 * scale:.2f}"/>
    <path d="{z_in_badge}" fill="#FFFFFF"/>
  </g>
</svg>
'''


def build_tray_svg(viewbox: int = 32) -> str:
    """生成 32×32 单色数据库圆柱 + Z 徽章模板矢量（用于 macOS 菜单栏与单色 UI）。"""
    # 数据库圆柱（略向左上方偏移）+ 右下角反白镂空 Z 徽章
    cx, rx, ry = 13.5, 9.5, 3.3
    b1 = db_band_path(cx, rx, ry, 8.6, 13.2)
    b2 = db_band_path(cx, rx, ry, 14.9, 19.5)
    b3 = db_band_path(cx, rx, ry, 21.2, 25.8)

    # 右下角圆角徽章外框与镂空 Z
    badge_x, badge_y, badge_w, badge_h = 16.2, 15.8, 12.6, 12.6
    z_cut = make_z_path(18.7, 18.3, 26.3, 25.9, rail_h=1.85, corner_r=0.45, inner_r=0.2)

    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {viewbox} {viewbox}" width="{viewbox}" height="{viewbox}">
  <defs>
    <mask id="trayMask">
      <rect width="{viewbox}" height="{viewbox}" fill="white"/>
      <!-- 徽章周围留出清晰负空间隔离槽 -->
      <rect x="{badge_x - 1.5:.2f}" y="{badge_y - 1.5:.2f}" width="{badge_w + 3.0:.2f}" height="{badge_h + 3.0:.2f}" rx="4.2" fill="black"/>
    </mask>
    <mask id="zBadgeMask">
      <rect x="{badge_x:.2f}" y="{badge_y:.2f}" width="{badge_w:.2f}" height="{badge_h:.2f}" rx="3.2" fill="white"/>
      <path d="{z_cut}" fill="black"/>
    </mask>
  </defs>
  <g mask="url(#trayMask)" fill="currentColor">
    <ellipse cx="{cx:.2f}" cy="7.4" rx="{rx:.2f}" ry="{ry:.2f}"/>
    <path d="{b1}"/>
    <path d="{b2}" fill-opacity="0.88"/>
    <path d="{b3}" fill-opacity="0.78"/>
  </g>
  <rect x="{badge_x:.2f}" y="{badge_y:.2f}" width="{badge_w:.2f}" height="{badge_h:.2f}" rx="3.2" fill="currentColor" mask="url(#zBadgeMask)"/>
</svg>
'''


def find_chrome(explicit: str | None) -> str:
    if explicit:
        explicit_path = Path(explicit)
        if explicit_path.exists():
            return str(explicit_path)
        resolved = shutil.which(explicit)
        if resolved:
            return resolved
        raise RuntimeError(f"指定的浏览器路径不存在或不可执行：{explicit}")
    candidates = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        shutil.which("google-chrome") or "",
        shutil.which("google-chrome-stable") or "",
        shutil.which("chromium") or "",
        shutil.which("chromium-browser") or "",
        shutil.which("msedge") or "",
        os.path.expandvars(r"%ProgramFiles%\Google\Chrome\Application\chrome.exe"),
        os.path.expandvars(r"%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe"),
    ]
    for path in candidates:
        if path and Path(path).exists():
            return path
    raise RuntimeError(
        "未找到可用的 Google Chrome / Chromium / Edge，无法栅格化 SVG；"
        "请安装上述浏览器或通过 --chrome <path> 指定可执行文件路径。"
    )


def render_svg_to_png(chrome: str, svg_path: Path, png_path: Path, size: int) -> None:
    subprocess.run(
        [
            chrome,
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--default-background-color=00000000",
            f"--window-size={size},{size}",
            "--force-device-scale-factor=1",
            f"--screenshot={png_path}",
            svg_path.resolve().as_uri(),
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def resize_png(src_png: Path, dst_png: Path, size: int) -> None:
    """跨平台等比缩放 PNG：优先 macOS sips，回退 Pillow (PIL) 或 ImageMagick。"""
    if shutil.which("sips"):
        subprocess.run(
            ["sips", "-z", str(size), str(size), str(src_png), "--out", str(dst_png)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return

    try:
        from PIL import Image  # type: ignore[import-not-found]
    except ImportError:
        Image = None

    if Image is not None:
        resampling = getattr(Image, "Resampling", Image).LANCZOS
        with Image.open(src_png) as img:
            resized = img.resize((size, size), resampling)
            resized.save(dst_png, format="PNG")
        return

    magick = shutil.which("magick")
    if magick:
        subprocess.run(
            [magick, str(src_png), "-resize", f"{size}x{size}", str(dst_png)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return

    convert = shutil.which("convert")
    if convert:
        subprocess.run(
            [convert, str(src_png), "-resize", f"{size}x{size}", str(dst_png)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return

    raise RuntimeError(
        "缺少 PNG 缩放后端（未检测到 macOS sips、Python Pillow 或 ImageMagick）。"
        "在 Linux/Windows 上请运行 `pip install pillow` 或安装 ImageMagick 后重试。"
    )


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    """组装标准 PNG 块（长度 + 类型 + 载荷 + CRC32）。"""
    crc = zlib.crc32(chunk_type)
    crc = zlib.crc32(data, crc) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def _paeth_predictor(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def _unfilter_scanlines(raw: bytes, width: int, height: int, bpp: int) -> list[bytes]:
    """还原 PNG 逐行滤波后的原始像素扫描行。"""
    stride = width * bpp
    expected = height * (1 + stride)
    if len(raw) != expected:
        raise ValueError(f"PNG 扫描行长度异常: got {len(raw)}, expected {expected}")
    rows: list[bytes] = []
    prev = bytes(stride)
    pos = 0
    for _ in range(height):
        ftype = raw[pos]
        line = raw[pos + 1 : pos + 1 + stride]
        pos += 1 + stride
        recon = bytearray(stride)
        if ftype == 0:
            recon[:] = line
        elif ftype == 1:
            for i in range(stride):
                left = recon[i - bpp] if i >= bpp else 0
                recon[i] = (line[i] + left) & 0xFF
        elif ftype == 2:
            for i in range(stride):
                recon[i] = (line[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(stride):
                left = recon[i - bpp] if i >= bpp else 0
                recon[i] = (line[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(stride):
                left = recon[i - bpp] if i >= bpp else 0
                up = prev[i]
                up_left = prev[i - bpp] if i >= bpp else 0
                recon[i] = (line[i] + _paeth_predictor(left, up, up_left)) & 0xFF
        else:
            raise ValueError(f"不支持的 PNG 滤波类型: {ftype}")
        row_bytes = bytes(recon)
        rows.append(row_bytes)
        prev = row_bytes
    return rows


def _filter_scanlines_adaptive(rows: list[bytes], bpp: int) -> bytes:
    """按 PNG 最小绝对残差启发式为每行择优滤波（100% 像素级无损）。"""
    if not rows:
        return b""
    stride = len(rows[0])
    out = bytearray()
    prev = bytes(stride)
    for row in rows:
        best_score = 1 << 60
        best_line: bytes = b""
        for ftype in (0, 1, 2, 3, 4):
            cand = bytearray(1 + stride)
            cand[0] = ftype
            score = 0
            if ftype == 0:
                for i in range(stride):
                    v = row[i]
                    cand[1 + i] = v
                    score += v if v < 128 else 256 - v
            elif ftype == 1:
                for i in range(stride):
                    left = row[i - bpp] if i >= bpp else 0
                    v = (row[i] - left) & 0xFF
                    cand[1 + i] = v
                    score += v if v < 128 else 256 - v
            elif ftype == 2:
                for i in range(stride):
                    v = (row[i] - prev[i]) & 0xFF
                    cand[1 + i] = v
                    score += v if v < 128 else 256 - v
            elif ftype == 3:
                for i in range(stride):
                    left = row[i - bpp] if i >= bpp else 0
                    v = (row[i] - ((left + prev[i]) >> 1)) & 0xFF
                    cand[1 + i] = v
                    score += v if v < 128 else 256 - v
            else:
                for i in range(stride):
                    left = row[i - bpp] if i >= bpp else 0
                    up = prev[i]
                    up_left = prev[i - bpp] if i >= bpp else 0
                    v = (row[i] - _paeth_predictor(left, up, up_left)) & 0xFF
                    cand[1 + i] = v
                    score += v if v < 128 else 256 - v
            if score < best_score:
                best_score = score
                best_line = bytes(cand)
        out.extend(best_line)
        prev = row
    return bytes(out)


def optimize_png_lossless(png_bytes: bytes) -> bytes:
    """无损压缩 PNG：剥离 eXIf/iCCP/pHYs 等非必要元数据块并执行自适应滤波 + zlib level 9 重压缩。"""
    png_sig = b"\x89PNG\r\n\x1a\n"
    if not png_bytes.startswith(png_sig):
        return png_bytes

    pos = 8
    ihdr_data: bytes | None = None
    kept_pre_idat: list[tuple[bytes, bytes]] = []
    idat_payload = bytearray()

    # 仅保留关键渲染块与 sRGB 色彩意图（13B），剥离 eXIf/iCCP/tEXt/zTXt/iTXt/pHYs/tIME 等冗余元数据
    keep_types = {b"PLTE", b"tRNS", b"sRGB"}

    while pos + 12 <= len(png_bytes):
        length = struct.unpack_from(">I", png_bytes, pos)[0]
        ctype = png_bytes[pos + 4 : pos + 8]
        cdata = png_bytes[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            ihdr_data = cdata
        elif ctype == b"IDAT":
            idat_payload.extend(cdata)
        elif ctype in keep_types:
            kept_pre_idat.append((ctype, cdata))
        elif ctype == b"IEND":
            break

    if ihdr_data is None or not idat_payload:
        return png_bytes

    raw_scanlines = zlib.decompress(bytes(idat_payload))
    best_compressed = zlib.compress(raw_scanlines, level=9)

    width, height, bit_depth, color_type, comp, flt, interlace = struct.unpack(
        ">IIBBBBB", ihdr_data
    )
    channels_map = {0: 1, 2: 3, 4: 2, 6: 4}
    if (
        bit_depth == 8
        and comp == 0
        and flt == 0
        and interlace == 0
        and color_type in channels_map
    ):
        bpp = channels_map[color_type]
        try:
            rows = _unfilter_scanlines(raw_scanlines, width, height, bpp)
            adaptive_raw = _filter_scanlines_adaptive(rows, bpp)
            # 像素级无损自检，确保重建后与原图逐字节一致
            if _unfilter_scanlines(adaptive_raw, width, height, bpp) == rows:
                adaptive_compressed = zlib.compress(adaptive_raw, level=9)
                if len(adaptive_compressed) < len(best_compressed):
                    best_compressed = adaptive_compressed
        except Exception:
            pass

    rebuilt = bytearray(png_sig)
    rebuilt.extend(_png_chunk(b"IHDR", ihdr_data))
    for ctype, cdata in kept_pre_idat:
        rebuilt.extend(_png_chunk(ctype, cdata))
    rebuilt.extend(_png_chunk(b"IDAT", best_compressed))
    rebuilt.extend(_png_chunk(b"IEND", b""))
    return bytes(rebuilt) if len(rebuilt) < len(png_bytes) else png_bytes


def build_icns(
    master_1024: Path,
    out_icns: Path,
    existing_pngs: dict[int, Path] | None = None,
) -> None:
    """直拼标准 macOS 多分辨率 .icns（绕开 iconutil 反膨胀重编码，跨平台全帧无损 PNG 压缩）。"""
    # macOS 10.7+（ZQL 最低要求 macOS 13.0）完整标准 PNG-in-ICNS 槽位
    slots: list[tuple[bytes, int]] = [
        (b"icp4", 16),    # 16x16 @1x
        (b"icp5", 32),    # 32x32 @1x
        (b"ic11", 32),    # 16x16 @2x
        (b"ic12", 64),    # 32x32 @2x
        (b"ic07", 128),   # 128x128 @1x
        (b"ic13", 256),   # 128x128 @2x
        (b"ic08", 256),   # 256x256 @1x
        (b"ic14", 512),   # 256x256 @2x
        (b"ic09", 512),   # 512x512 @1x
        (b"ic10", 1024),  # 512x512 @2x
    ]

    optimized_by_size: dict[int, bytes] = {}
    with tempfile.TemporaryDirectory(prefix="zql-icns-build-") as tmp:
        tmp_path = Path(tmp)
        for sz in sorted({s for _, s in slots}):
            if sz == 1024:
                raw_bytes = master_1024.read_bytes()
            elif existing_pngs and sz in existing_pngs and existing_pngs[sz].exists():
                raw_bytes = existing_pngs[sz].read_bytes()
            else:
                resized = tmp_path / f"icon-{sz}.png"
                resize_png(master_1024, resized, sz)
                raw_bytes = resized.read_bytes()
            optimized_by_size[sz] = optimize_png_lossless(raw_bytes)

    chunks: list[tuple[bytes, bytes]] = []
    for tag, sz in slots:
        chunks.append((tag, optimized_by_size[sz]))

    # 写入标准 TOC 索引块（便于 CoreServices / LaunchServices 快速定位各尺寸槽位）
    toc_payload = bytearray()
    for tag, payload in chunks:
        toc_payload.extend(tag)
        toc_payload.extend(struct.pack(">I", 8 + len(payload)))
    toc_chunk = b"TOC " + struct.pack(">I", 8 + len(toc_payload)) + bytes(toc_payload)

    body = bytearray(toc_chunk)
    for tag, payload in chunks:
        body.extend(tag)
        body.extend(struct.pack(">I", 8 + len(payload)))
        body.extend(payload)

    total_len = 8 + len(body)
    out_icns.write_bytes(b"icns" + struct.pack(">I", total_len) + bytes(body))


def build_ico(master_1024: Path, out_ico: Path) -> None:
    """将多尺寸 PNG 帧打包为标准 Windows 多分辨率 .ico（Vista+ PNG-in-ICO 规范）。"""
    sizes = [16, 24, 32, 48, 64, 128, 256]
    frames: list[tuple[int, bytes]] = []
    with tempfile.TemporaryDirectory(prefix="zql-ico-") as tmp:
        tmp_path = Path(tmp)
        for sz in sizes:
            p = tmp_path / f"zql-{sz}.png"
            resize_png(master_1024, p, sz)
            frames.append((sz, p.read_bytes()))

    header = struct.pack("<HHH", 0, 1, len(frames))
    entries = bytearray()
    payload = bytearray()
    offset = 6 + 16 * len(frames)
    for sz, png_bytes in frames:
        dim = 0 if sz >= 256 else sz
        entries.extend(
            struct.pack(
                "<BBBBHHII",
                dim,
                dim,
                0,
                0,
                1,
                32,
                len(png_bytes),
                offset,
            )
        )
        payload.extend(png_bytes)
        offset += len(png_bytes)

    out_ico.write_bytes(header + bytes(entries) + bytes(payload))


def main() -> None:
    parser = argparse.ArgumentParser(description="生成 ZQL 全平台图标资产")
    parser.add_argument("--chrome", default=None, help="指定 Chrome/Chromium 可执行文件路径")
    parser.add_argument(
        "--icns-only",
        action="store_true",
        help="仅基于已有 assets/icons/zql.png（及同目录多尺寸 PNG）重新无损生成 assets/icons/zql.icns，不改动其他资产",
    )
    args = parser.parse_args()

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    master_1024 = OUT_DIR / "zql.png"

    if args.icns_only:
        if not master_1024.exists():
            raise RuntimeError(f"缺少母版图标文件：{master_1024.relative_to(REPO_ROOT)}")
        existing = {
            512: OUT_DIR / "zql-512.png",
            256: OUT_DIR / "zql-256.png",
            128: OUT_DIR / "zql-128.png",
        }
        out_icns = OUT_DIR / "zql.icns"
        build_icns(master_1024, out_icns, existing_pngs=existing)
        print(
            f"已无损重新生成 {out_icns.relative_to(REPO_ROOT)} ({out_icns.stat().st_size:,} bytes)"
        )
        return

    app_svg = OUT_DIR / "zql.svg"
    mark_svg = OUT_DIR / "zql-mark.svg"
    tray_svg = OUT_DIR / "zql-tray.svg"

    app_svg.write_text(build_app_icon_svg(full_bleed=False), encoding="utf-8")
    mark_svg.write_text(build_app_icon_svg(full_bleed=True), encoding="utf-8")
    tray_svg.write_text(build_tray_svg(viewbox=32), encoding="utf-8")

    chrome = find_chrome(args.chrome)
    render_svg_to_png(chrome, app_svg, master_1024, 1024)

    for sz in (512, 256, 128):
        resize_png(master_1024, OUT_DIR / f"zql-{sz}.png", sz)

    with tempfile.TemporaryDirectory(prefix="zql-mark-") as tmp:
        mark_1024 = Path(tmp) / "zql-mark-1024.png"
        render_svg_to_png(chrome, mark_svg, mark_1024, 1024)
        resize_png(mark_1024, OUT_DIR / "zql-mark-128.png", 128)

    existing = {
        512: OUT_DIR / "zql-512.png",
        256: OUT_DIR / "zql-256.png",
        128: OUT_DIR / "zql-128.png",
    }
    build_icns(master_1024, OUT_DIR / "zql.icns", existing_pngs=existing)
    build_ico(master_1024, OUT_DIR / "zql.ico")

    print("已生成 ZQL 方案 1 产品图标资产至:", OUT_DIR.relative_to(REPO_ROOT))
    for p in sorted(OUT_DIR.iterdir()):
        print(f"  - {p.name:18s} ({p.stat().st_size:,} bytes)")


if __name__ == "__main__":
    main()
