#!/usr/bin/env python3
"""从 assets/icons/raw 原稿生成透明应用图标与托盘图标（可重复执行）。

用法（仓库根目录）：
    python scripts/icons/generate-icons.py

仅依赖 Pillow 与 pnpm exec tauri icon；不修改 assets/icons/raw 下的原始素材。
"""

from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageOps

REPO_ROOT = Path(__file__).resolve().parents[2]
RAW_DIR = REPO_ROOT / "assets" / "icons" / "raw"
OUT_DIR = REPO_ROOT / "src-tauri" / "icons"

APP_SOURCE = RAW_DIR / "app-icon.jpg"
TRAY_SOURCE = RAW_DIR / "tray-icon.jpg"

APP_WORK_SIZE = 1024
# 外侧背景最大亮度约 33，圆角方框描边最暗约 42；取中间值避免泛洪穿越描边。
APP_OUTSIDE_THRESHOLD = 34
APP_OUTSIDE_MARKER = 128

TRAY_WORK_SIZE = 512
TRAY_GREEN = (36, 192, 93)
TRAY_ALPHA_FLOOR = 0.06
# LANCZOS 缩放会在锐利边缘外产生低 alpha 振铃；低于该值直接归零避免灰边残留。
RESIZE_ALPHA_FLOOR = 8

TRAY_STATE_DOTS = {
    "tray-connected.png": (34, 197, 94),  # #22C55E
    "tray-disconnected.png": (156, 163, 175),  # #9CA3AF
    "tray-editing.png": (245, 158, 11),  # #F59E0B
}


def build_transparent_app_icon(source: Path) -> Image.Image:
    """去除圆角方框外围深色背景，保留圆角方框本体与柔和抗锯齿轮廓。"""
    image = Image.open(source).convert("RGB").resize(
        (APP_WORK_SIZE, APP_WORK_SIZE), Image.Resampling.LANCZOS
    )
    gray = image.convert("L")

    # 圆角方框外侧为深色背景（亮度 < 48），内侧由亮色描边包围。
    # 从四角泛洪仅标记与图像边缘连通的背景区域，避免误伤方框内部深色像素。
    outside_mask = gray.point(
        lambda value: 255 if value < APP_OUTSIDE_THRESHOLD else 0, mode="L"
    )
    corners = [
        (0, 0),
        (APP_WORK_SIZE - 1, 0),
        (0, APP_WORK_SIZE - 1),
        (APP_WORK_SIZE - 1, APP_WORK_SIZE - 1),
    ]
    for corner in corners:
        if outside_mask.getpixel(corner) == 255:
            ImageDraw.floodfill(
                outside_mask, corner, APP_OUTSIDE_MARKER, thresh=0
            )

    outside = outside_mask.point(
        lambda value: 255 if value == APP_OUTSIDE_MARKER else 0, mode="L"
    )
    alpha = ImageOps.invert(outside)
    alpha = alpha.filter(ImageFilter.GaussianBlur(radius=1.1))
    # 保持方框内部实心，仅让外轮廓保留过渡抗锯齿。
    alpha = alpha.point(
        lambda value: 0 if value < 8 else (255 if value > 247 else value),
        mode="L",
    )

    rgba = image.convert("RGBA")
    rgba.putalpha(alpha)
    return rgba


def estimate_tray_background(image: Image.Image, frame: int = 12) -> tuple[float, float, float]:
    width, height = image.size
    pixels = image.load()
    total_r = total_g = total_b = count = 0
    for y in range(height):
        for x in range(width):
            if x < frame or x >= width - frame or y < frame or y >= height - frame:
                r, g, b = pixels[x, y]
                total_r += r
                total_g += g
                total_b += b
                count += 1
    if count == 0:
        return (139.0, 136.0, 130.0)
    return (total_r / count, total_g / count, total_b / count)


def build_clean_tray_master(source: Path) -> Image.Image:
    """精确去除均匀灰底，输出纯白 TS 与绿色声波弧的透明 PNG 主图。"""
    image = Image.open(source).convert("RGB").resize(
        (TRAY_WORK_SIZE, TRAY_WORK_SIZE), Image.Resampling.LANCZOS
    )
    bg_r, bg_g, bg_b = estimate_tray_background(image)

    fg_r, fg_g, fg_b = TRAY_GREEN
    vec_r = fg_r - bg_r
    vec_g = fg_g - bg_g
    vec_b = fg_b - bg_b
    vec_norm = vec_r * vec_r + vec_g * vec_g + vec_b * vec_b
    white_denom = (255.0 - bg_r, 255.0 - bg_g, 255.0 - bg_b)

    pixels = image.load()
    data: list[tuple[int, int, int, int]] = []
    for y in range(TRAY_WORK_SIZE):
        for x in range(TRAY_WORK_SIZE):
            r, g, b = pixels[x, y]
            green_score = g - max(r, b)
            if green_score > 10:
                dr = r - bg_r
                dg = g - bg_g
                db = b - bg_b
                alpha = (dr * vec_r + dg * vec_g + db * vec_b) / vec_norm
                alpha = max(0.0, min(1.0, alpha))
                if alpha < TRAY_ALPHA_FLOOR:
                    data.append((0, 0, 0, 0))
                else:
                    data.append((fg_r, fg_g, fg_b, round(alpha * 255)))
            else:
                alpha_r = max(0.0, (r - bg_r) / white_denom[0])
                alpha_g = max(0.0, (g - bg_g) / white_denom[1])
                alpha_b = max(0.0, (b - bg_b) / white_denom[2])
                alpha = min(1.0, max(alpha_r, alpha_g, alpha_b))
                if alpha < TRAY_ALPHA_FLOOR:
                    data.append((0, 0, 0, 0))
                else:
                    data.append((255, 255, 255, round(alpha * 255)))

    output = Image.new("RGBA", (TRAY_WORK_SIZE, TRAY_WORK_SIZE))
    output.putdata(data)
    return output


def _pixels(image: Image.Image):
    getter = getattr(image, "get_flattened_data", None)
    if callable(getter):
        return getter()
    return image.getdata()


def resize_rgba_premultiplied(image: Image.Image, size: int) -> Image.Image:
    rgba = image.convert("RGBA")
    r, g, b, a = rgba.split()
    rp = ImageChops.multiply(r, a)
    gp = ImageChops.multiply(g, a)
    bp = ImageChops.multiply(b, a)
    resample = Image.Resampling.LANCZOS
    rp_resized = rp.resize((size, size), resample)
    gp_resized = gp.resize((size, size), resample)
    bp_resized = bp.resize((size, size), resample)
    a_resized = a.resize((size, size), resample)

    output_data: list[tuple[int, int, int, int]] = []
    for pr, pg, pb, pa in zip(
        _pixels(rp_resized),
        _pixels(gp_resized),
        _pixels(bp_resized),
        _pixels(a_resized),
    ):
        if pa <= RESIZE_ALPHA_FLOOR:
            output_data.append((0, 0, 0, 0))
        else:
            output_data.append(
                (
                    min(255, round(pr * 255 / pa)),
                    min(255, round(pg * 255 / pa)),
                    min(255, round(pb * 255 / pa)),
                    pa,
                )
            )
    result = Image.new("RGBA", (size, size))
    result.putdata(output_data)
    return result


def build_dot_overlay(size: int, color: tuple[int, int, int]) -> Image.Image:
    scale = 4
    big = size * scale
    overlay = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    draw = ImageDraw.Draw(overlay)
    center = big * 0.78
    radius = big * 0.145
    outline = max(2.0, big * 0.04)
    draw.ellipse(
        [
            center - radius - outline,
            center - radius - outline,
            center + radius + outline,
            center + radius + outline,
        ],
        fill=(15, 17, 21, 235),
    )
    draw.ellipse(
        [
            center - radius,
            center - radius,
            center + radius,
            center + radius,
        ],
        fill=(*color, 255),
    )
    return resize_rgba_premultiplied(overlay, size)


def run_tauri_icon(app_icon: Image.Image) -> None:
    pnpm = shutil.which("pnpm.cmd") or shutil.which("pnpm")
    if not pnpm:
        raise RuntimeError("未找到 pnpm，无法执行 tauri icon")
    with tempfile.TemporaryDirectory(prefix="ts-overlay-icon-") as tmp_dir:
        app_png = Path(tmp_dir) / "app-icon-transparent.png"
        app_icon.save(app_png, format="PNG")
        subprocess.run(
            [
                pnpm,
                "exec",
                "tauri",
                "icon",
                str(app_png),
                "--output",
                str(OUT_DIR),
            ],
            cwd=str(REPO_ROOT),
            check=True,
        )
    # 本项目仅面向 Windows 桌面端，清理 tauri icon 顺带生成的移动端资源目录。
    for mobile_dir in ("ios", "android"):
        shutil.rmtree(OUT_DIR / mobile_dir, ignore_errors=True)


def validate_png_corners(path: Path) -> tuple[int, int, str]:
    image = Image.open(path)
    if image.mode != "RGBA":
        raise AssertionError(f"{path.name} 不是 RGBA：{image.mode}")
    width, height = image.size
    corners = [(0, 0), (width - 1, 0), (0, height - 1), (width - 1, height - 1)]
    alphas = [image.getpixel(point)[3] for point in corners]
    if any(alpha != 0 for alpha in alphas):
        raise AssertionError(f"{path.name} 四角未透明：{alphas}")
    return (width, height, image.mode)


def validate_ico(path: Path) -> list[tuple[int, str]]:
    ico = Image.open(path)
    sizes = sorted(ico.ico.sizes())
    if not sizes:
        raise AssertionError(f"{path.name} 不含任何分辨率")
    results: list[tuple[int, str]] = []
    for size in sizes:
        frame = ico.ico.getimage(size)
        if frame.mode != "RGBA":
            frame = frame.convert("RGBA")
        width, height = frame.size
        corners = [
            (0, 0),
            (width - 1, 0),
            (0, height - 1),
            (width - 1, height - 1),
        ]
        alphas = [frame.getpixel(point)[3] for point in corners]
        if any(alpha != 0 for alpha in alphas):
            raise AssertionError(f"{path.name} {size}px 四角未透明：{alphas}")
        results.append((width, frame.mode))
    return results


def main() -> int:
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    app_icon = build_transparent_app_icon(APP_SOURCE)
    run_tauri_icon(app_icon)

    tray_master = build_clean_tray_master(TRAY_SOURCE)
    tray_64 = resize_rgba_premultiplied(tray_master, 64)
    tray_32 = resize_rgba_premultiplied(tray_master, 32)
    tray_64.save(OUT_DIR / "tray-base.png", format="PNG")
    tray_64.save(OUT_DIR / "tray-64.png", format="PNG")
    tray_32.save(OUT_DIR / "tray-32.png", format="PNG")

    for filename, color in TRAY_STATE_DOTS.items():
        dot = build_dot_overlay(64, color)
        variant = Image.alpha_composite(tray_64, dot)
        variant.save(OUT_DIR / filename, format="PNG")

    print("图标校验结果：")
    for filename in [
        "tray-base.png",
        "tray-64.png",
        "tray-32.png",
        *TRAY_STATE_DOTS.keys(),
    ]:
        width, height, mode = validate_png_corners(OUT_DIR / filename)
        print(f"  {filename}: {width}x{height} {mode} 四角 alpha=0 PASS")

    for filename in ["icon.ico", "32x32.png", "128x128.png", "128x128@2x.png"]:
        path = OUT_DIR / filename
        if not path.exists():
            continue
        if filename.endswith(".ico"):
            frames = validate_ico(path)
            detail = ", ".join(f"{size}x{size} {mode}" for size, mode in frames)
            print(f"  {filename}: {detail} 透明通道 PASS")
        else:
            width, height, mode = validate_png_corners(path)
            print(f"  {filename}: {width}x{height} {mode} 四角 alpha=0 PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
