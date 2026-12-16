#!/usr/bin/env python3
"""Build the Azure app icon (PNG + multi-size ICO) from scratch.

The artwork follows the attached Azure icon: a blue-to-purple rounded square,
a glowing white gamepad, a blue D-pad and four purple/blue face buttons.
Run: python3 tools/make_icon.py
"""
from __future__ import annotations

import argparse
import math
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
S = 2048  # supersampled working canvas
K = S / 1024.0  # design coordinates are in 1024 space


def sc(*values: float) -> list[float]:
    return [v * K for v in values]


def pt(x: float, y: float) -> tuple[float, float]:
    return (x * K, y * K)


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def hex_rgb(value: str) -> tuple[int, int, int]:
    value = value.lstrip("#")
    return tuple(int(value[i : i + 2], 16) for i in (0, 2, 4))  # type: ignore[return-value]


def diagonal_gradient(size: int, c0: str, c1: str, horizontal: float = 0.5) -> Image.Image:
    """Small gradient raster, upscaled by the caller."""
    r0, g0, b0 = hex_rgb(c0)
    r1, g1, b1 = hex_rgb(c1)
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        fy = y / (size - 1)
        for x in range(size):
            fx = x / (size - 1)
            t = fx * horizontal + fy * (1.0 - horizontal)
            t = max(0.0, min(1.0, t))
            px[x, y] = (
                round(lerp(r0, r1, t)),
                round(lerp(g0, g1, t)),
                round(lerp(b0, b1, t)),
            )
    return img


def cubic(p0, p1, p2, p3, steps: int = 28):
    out = []
    for i in range(1, steps + 1):
        t = i / steps
        u = 1.0 - t
        x = u**3 * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t**3 * p3[0]
        y = u**3 * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t**3 * p3[1]
        out.append((x, y))
    return out


def controller_outline() -> list[tuple[float, float]]:
    """Right half of the gamepad outline, in 1024 design coordinates."""
    path: list[tuple[float, float]] = []
    cur = (512.0, 381.0)
    path.append(cur)

    def line(p):
        nonlocal cur
        cur = p
        path.append(cur)

    def curve(c1, c2, p):
        nonlocal cur
        path.extend(cubic(cur, c1, c2, p))
        cur = p

    line((596.0, 373.0))
    curve((610.0, 372.0), (620.0, 360.0), (631.0, 351.0))
    curve((642.0, 345.0), (684.0, 345.0), (701.0, 353.0))
    curve((717.0, 361.0), (728.0, 373.0), (736.0, 393.0))
    curve((754.0, 437.0), (774.0, 520.0), (786.0, 600.0))
    curve((792.0, 646.0), (784.0, 690.0), (753.0, 702.0))
    curve((717.0, 713.0), (678.0, 688.0), (651.0, 628.0))
    curve((644.0, 613.0), (638.0, 603.0), (630.0, 600.0))
    curve((613.0, 607.0), (598.0, 614.0), (579.0, 614.0))
    curve((559.0, 614.0), (548.0, 605.0), (544.0, 589.0))
    line((480.0, 589.0))
    return path


def full_controller() -> list[tuple[float, float]]:
    right = controller_outline()
    left = [(1024.0 - x, y) for (x, y) in reversed(right[1:])]
    return right + left


def build_icon() -> Image.Image:
    # --- Background -----------------------------------------------------
    bg = diagonal_gradient(256, "#202e6b", "#1a2458", 0.35).resize((S, S), Image.Resampling.BICUBIC)
    icon = bg.convert("RGBA")

    # --- Rounded square with blue -> purple gradient --------------------
    sq_c0 = (96.0, 96.0, 928.0, 928.0)
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle(sc(*sq_c0), radius=158.0 * K, fill=255)
    grad = diagonal_gradient(320, "#1b56b2", "#521b7d", 0.55).resize((S, S), Image.Resampling.BICUBIC)
    # subtle lighter sheen at the top
    sheen = Image.new("RGBA", (S, S), (120, 165, 255, 0))
    sheen_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(sheen_mask).ellipse(sc(90.0, 40.0, 760.0, 420.0), fill=38)
    sheen_mask = sheen_mask.filter(ImageFilter.GaussianBlur(70.0 * K))
    sheen.putalpha(ImageChops.multiply(sheen_mask, mask))
    grad_rgba = grad.convert("RGBA")
    grad_rgba = Image.alpha_composite(grad_rgba, Image.composite(sheen, Image.new("RGBA", (S, S), (0, 0, 0, 0)), mask))
    icon.paste(grad_rgba, (0, 0), mask)

    # thin inner highlight line
    edge = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(edge).rounded_rectangle(sc(108.0, 108.0, 916.0, 916.0), radius=148.0 * K, outline=(160, 190, 255, 42), width=max(1, int(2.2 * K)))
    icon = Image.alpha_composite(icon, edge)

    # --- Controller silhouette ------------------------------------------
    outline = full_controller()
    poly = [pt(x, y) for x, y in outline]
    ctrl_layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(ctrl_layer).polygon(poly, fill=(251, 251, 253, 255))

    # soft glow around the controller
    alpha = ctrl_layer.getchannel("A")
    glow_a = alpha.filter(ImageFilter.GaussianBlur(30.0 * K)).point(lambda v: min(255, int(v * 0.72)))
    glow_b = alpha.filter(ImageFilter.GaussianBlur(68.0 * K)).point(lambda v: min(255, int(v * 0.46)))
    glow = Image.new("RGBA", (S, S), (158, 168, 255, 0))
    glow.putalpha(ImageChops.screen(glow_a, glow_b))
    icon = Image.alpha_composite(icon, glow)

    # soft drop shadow below the controller
    shadow = Image.new("RGBA", (S, S), (10, 14, 48, 0))
    shadow_a = Image.new("L", (S, S), 0)
    ImageDraw.Draw(shadow_a).polygon([pt(x, y + 14.0) for x, y in outline], fill=95)
    shadow_a = shadow_a.filter(ImageFilter.GaussianBlur(22.0 * K))
    shadow.putalpha(shadow_a)
    icon = Image.alpha_composite(icon, shadow)

    icon = Image.alpha_composite(icon, ctrl_layer)
    draw = ImageDraw.Draw(icon)

    # --- D-pad (blue plus with a white X cut through the middle) -------
    dp_blue = hex_rgb("#294a95") + (255,)
    white = (251, 251, 253, 255)
    draw.rounded_rectangle(sc(334.0, 412.0, 370.0, 520.0), radius=9.0 * K, fill=dp_blue)
    draw.rounded_rectangle(sc(301.0, 448.0, 403.0, 484.0), radius=9.0 * K, fill=dp_blue)
    x_width = max(2, int(12.0 * K))
    draw.line([pt(331.0, 443.0), pt(373.0, 489.0)], fill=white, width=x_width)
    draw.line([pt(373.0, 443.0), pt(331.0, 489.0)], fill=white, width=x_width)
    # small white caps keep the cut ends clean
    cap_r = 6.0 * K
    for cx, cy in ((331.0, 443.0), (373.0, 489.0), (373.0, 443.0), (331.0, 489.0)):
        x, y = pt(cx, cy)
        draw.ellipse([x - cap_r, y - cap_r, x + cap_r, y + cap_r], fill=white)

    # --- Face buttons ----------------------------------------------------
    face_purple = hex_rgb("#5b3a93") + (255,)
    face_blue = hex_rgb("#2e5aa8") + (255,)
    cx, cy, d, r = 666.0, 462.0, 33.0, 16.5
    for bx, by, color in (
        (cx, cy - d, face_purple),
        (cx - d, cy, face_purple),
        (cx + d, cy, face_purple),
        (cx, cy + d, face_blue),
    ):
        x, y = pt(bx, by)
        rr = r * K
        draw.ellipse([x - rr, y - rr, x + rr, y + rr], fill=color)

    return icon.resize((1024, 1024), Image.Resampling.LANCZOS)


def export_all(icon: Image.Image) -> None:
    assets = ROOT / "assets"
    icons = ROOT / "icons"
    assets.mkdir(exist_ok=True)
    icons.mkdir(exist_ok=True)

    icon.save(assets / "icon.png", "PNG", optimize=True)
    icon.resize((256, 256), Image.Resampling.LANCZOS).save(assets / "icon-256.png", "PNG", optimize=True)

    icon.resize((512, 512), Image.Resampling.LANCZOS).save(icons / "icon.png", "PNG", optimize=True)
    icon.resize((32, 32), Image.Resampling.LANCZOS).save(icons / "32x32.png", "PNG", optimize=True)
    icon.resize((128, 128), Image.Resampling.LANCZOS).save(icons / "128x128.png", "PNG", optimize=True)
    icon.resize((256, 256), Image.Resampling.LANCZOS).save(icons / "128x128@2x.png", "PNG", optimize=True)

    ico_sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    icon.save(assets / "icon.ico", format="ICO", sizes=ico_sizes)
    (icons / "icon.ico").write_bytes((assets / "icon.ico").read_bytes())
    print("Wrote assets/icon.png, assets/icon-256.png, assets/icon.ico and icons/*")


def icon_from_source(path: Path) -> Image.Image:
    """Use an existing picture as the icon: center-crop it to a square and resize."""
    source = Image.open(path).convert("RGBA")
    side = min(source.size)
    left = (source.width - side) // 2
    top = (source.height - side) // 2
    return source.crop((left, top, left + side, top + side)).resize((1024, 1024), Image.Resampling.LANCZOS)


def main() -> None:
    parser = argparse.ArgumentParser(description="Build the Azure PNG/ICO icon files.")
    parser.add_argument(
        "--from",
        dest="source",
        type=Path,
        help="Use this PNG/JPEG (for example the original attached icon) instead of the built-in drawing.",
    )
    args = parser.parse_args()
    icon = icon_from_source(args.source) if args.source else build_icon()
    export_all(icon)


if __name__ == "__main__":
    main()
