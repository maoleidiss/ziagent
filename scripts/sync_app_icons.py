"""从桌面端定稿 C2 原图同步生成 Android 17 (自适应+传统多分辨率) 与 macOS App 图标。"""
import argparse
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
MASTER = ROOT / "docs" / "design" / "assets" / "terminal-c2-proposal" / "ziagent-logo-c2.png"
ANDROID_RES = ROOT / "apps" / "mobile" / "android" / "app" / "src" / "main" / "res"
MACOS_ICONSET = ROOT / "apps" / "desktop" / "macos" / "Runner" / "Assets.xcassets" / "AppIcon.appiconset"

MIPMAP_SIZES = {
    "mipmap-mdpi": 48,
    "mipmap-hdpi": 72,
    "mipmap-xhdpi": 96,
    "mipmap-xxhdpi": 144,
    "mipmap-xxxhdpi": 192,
}

MACOS_SIZES = (16, 32, 64, 128, 256, 512, 1024)


def build_squircle_icon(master: Image.Image, size: int) -> Image.Image:
    # 先在 1024 超采样分辨率裁剪成桌面端同款圆角方标，再 LANCZOS 下采样保持边缘锐利
    work_sz = 1024
    # 略微居中放大（较初始版 +2%）使手机端圆角图标占比更饱满协调
    crop_pad = int(master.width * 0.032)
    cropped = master.crop((crop_pad, crop_pad, master.width - crop_pad, master.height - crop_pad))
    base = cropped.resize((work_sz, work_sz), Image.Resampling.LANCZOS).convert("RGBA")

    pad = int(work_sz * 0.025)
    inner_sz = work_sz - pad * 2
    inner = base.resize((inner_sz, inner_sz), Image.Resampling.LANCZOS)

    mask = Image.new("L", (inner_sz, inner_sz), 0)
    radius = int(inner_sz * 0.225)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, inner_sz - 1, inner_sz - 1), radius=radius, fill=255)

    squircle = Image.new("RGBA", (inner_sz, inner_sz), (0, 0, 0, 0))
    squircle.paste(inner, (0, 0), mask)

    # 极细暖色描边（与桌面 app_icon.ico 质感一致）
    ring = Image.new("RGBA", (inner_sz, inner_sz), (0, 0, 0, 0))
    ImageDraw.Draw(ring).rounded_rectangle(
        (2, 2, inner_sz - 3, inner_sz - 3),
        radius=max(1, radius - 2),
        outline=(176, 128, 96, 46),
        width=4,
    )
    squircle = Image.alpha_composite(squircle, ring)

    # 轻微底影增强桌面/手机抽屉辨识度
    shadow_alpha = mask.point(lambda p: int(p * 0.14))
    shadow = Image.new("RGBA", (work_sz, work_sz), (0, 0, 0, 0))
    shadow_layer = Image.new("RGBA", (inner_sz, inner_sz), (42, 22, 10, 255))
    shadow_layer.putalpha(shadow_alpha)
    shadow.paste(shadow_layer, (pad, pad + int(work_sz * 0.012)))
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=work_sz * 0.016))

    canvas = Image.new("RGBA", (work_sz, work_sz), (0, 0, 0, 0))
    canvas = Image.alpha_composite(canvas, shadow)
    canvas.paste(squircle, (pad, pad), squircle)
    return canvas.resize((size, size), Image.Resampling.LANCZOS)


def build_round_icon(master: Image.Image, size: int) -> Image.Image:
    work_sz = 1024
    crop_pad = int(master.width * 0.032)
    cropped = master.crop((crop_pad, crop_pad, master.width - crop_pad, master.height - crop_pad))
    base = cropped.resize((work_sz, work_sz), Image.Resampling.LANCZOS).convert("RGBA")

    pad = int(work_sz * 0.025)
    inner_sz = work_sz - pad * 2
    inner = base.resize((inner_sz, inner_sz), Image.Resampling.LANCZOS)

    mask = Image.new("L", (inner_sz, inner_sz), 0)
    ImageDraw.Draw(mask).ellipse((0, 0, inner_sz - 1, inner_sz - 1), fill=255)
    out = Image.new("RGBA", (work_sz, work_sz), (0, 0, 0, 0))
    circle = Image.new("RGBA", (inner_sz, inner_sz), (0, 0, 0, 0))
    circle.paste(inner, (0, 0), mask)
    ImageDraw.Draw(circle).ellipse((2, 2, inner_sz - 3, inner_sz - 3), outline=(176, 128, 96, 46), width=4)
    out.paste(circle, (pad, pad), circle)
    return out.resize((size, size), Image.Resampling.LANCZOS)


def build_adaptive_foreground(master: Image.Image, size: int = 432) -> Image.Image:
    # Adaptive Icon 安全区为中心 66dp/108dp (~61%)，可视区约 72dp/108dp (~66.7%)；微放大 ~2% 对齐主流图标视觉占比
    bg_rgb = master.getpixel((6, 6))[:3]
    fg = Image.new("RGBA", (size, size), (*bg_rgb, 0))
    crop_pad = int(master.width * 0.016)
    trimmed = master.crop((crop_pad, crop_pad, master.width - crop_pad, master.height - crop_pad))
    portrait_sz = int(size * 0.742)
    portrait = trimmed.resize((portrait_sz, portrait_sz), Image.Resampling.LANCZOS).convert("RGBA")
    # 边缘柔化渐变，防止任何视差裁剪时出现矩形接缝
    edge_mask = Image.new("L", (portrait_sz, portrait_sz), 0)
    m_pad = int(portrait_sz * 0.025)
    ImageDraw.Draw(edge_mask).rounded_rectangle(
        (m_pad, m_pad, portrait_sz - m_pad - 1, portrait_sz - m_pad - 1),
        radius=int(portrait_sz * 0.18),
        fill=255,
    )
    edge_mask = edge_mask.filter(ImageFilter.GaussianBlur(radius=size * 0.022))
    portrait.putalpha(ImageChops.multiply(portrait.getchannel("A"), edge_mask))
    offset = (size - portrait_sz) // 2
    fg.paste(portrait, (offset, offset), portrait)
    return fg


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--android-only", action="store_true", help="Only regenerate Android launcher icons")
    args = parser.parse_args()

    master = Image.open(MASTER).convert("RGBA")
    bg_rgb = master.getpixel((6, 6))[:3]
    bg_hex = "#{:02X}{:02X}{:02X}".format(*bg_rgb)

    for folder, px in MIPMAP_SIZES.items():
        d = ANDROID_RES / folder
        d.mkdir(parents=True, exist_ok=True)
        build_squircle_icon(master, px).save(d / "ic_launcher.png", optimize=True)
        build_round_icon(master, px).save(d / "ic_launcher_round.png", optimize=True)

    drawable_nodpi = ANDROID_RES / "drawable-nodpi"
    drawable_nodpi.mkdir(parents=True, exist_ok=True)
    build_adaptive_foreground(master, 432).save(drawable_nodpi / "ic_launcher_foreground.png", optimize=True)

    anydpi = ANDROID_RES / "mipmap-anydpi-v26"
    anydpi.mkdir(parents=True, exist_ok=True)
    adaptive_xml = (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
        '    <background android:drawable="@color/ic_launcher_background" />\n'
        '    <foreground android:drawable="@drawable/ic_launcher_foreground" />\n'
        '</adaptive-icon>\n'
    )
    (anydpi / "ic_launcher.xml").write_text(adaptive_xml, encoding="utf-8")
    (anydpi / "ic_launcher_round.xml").write_text(adaptive_xml, encoding="utf-8")

    values_dir = ANDROID_RES / "values"
    values_dir.mkdir(parents=True, exist_ok=True)
    (values_dir / "colors.xml").write_text(
        f'<?xml version="1.0" encoding="utf-8"?>\n<resources>\n    <color name="ic_launcher_background">{bg_hex}</color>\n</resources>\n',
        encoding="utf-8",
    )

    if not args.android_only:
        MACOS_ICONSET.mkdir(parents=True, exist_ok=True)
        for px in MACOS_SIZES:
            build_squircle_icon(master, px).save(MACOS_ICONSET / f"app_icon_{px}.png", optimize=True)

    print(f"Generated icons from {MASTER.name} (bg={bg_hex}, android_only={args.android_only})")


if __name__ == "__main__":
    main()
