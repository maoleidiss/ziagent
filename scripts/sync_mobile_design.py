"""同步 Open Design 移动端/平板端 5 页原型的基础主题令牌、仅保留默认纯白极简主题、54 枚 SVG 图标路径、资源图与 3D 肖像片元着色器到 apps/mobile（只读外部设计目录）。"""
from pathlib import Path
import argparse
import hashlib
import os
import re
import shutil

ROOT = Path(__file__).resolve().parent.parent
MOBILE_DIR = ROOT / "apps" / "mobile"


def resolve_mobile_source() -> Path | None:
    for key in ("OPEN_DESIGN_MOBILE_DIR", "ZIAGENT_MOBILE_DESIGN_DIR"):
        raw = os.environ.get(key, "").strip()
        if raw:
            p = Path(raw).expanduser()
            if (p / "index.html").is_file():
                return p
    return None

ASSET_FILES = (
    "c2.webp",
    "c2-cutout.png",
)


def parse_css_color(raw: str) -> str | None:
    s = raw.strip()
    m_hex = re.fullmatch(r"#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})", s)
    if m_hex:
        h = m_hex.group(1)
        if len(h) == 6:
            return f"Color(0xFF{h.upper()})"
        return f"Color(0x{h[6:8].upper()}{h[0:6].upper()})"
    m_rgba = re.fullmatch(
        r"rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([0-9.]+))?\s*\)", s
    )
    if m_rgba:
        r, g, b = int(m_rgba.group(1)), int(m_rgba.group(2)), int(m_rgba.group(3))
        alpha_f = float(m_rgba.group(4)) if m_rgba.group(4) is not None else 1.0
        a = max(0, min(255, round(alpha_f * 255)))
        return f"Color(0x{a:02X}{r:02X}{g:02X}{b:02X})"
    return None


def extract_gradient_colors(
    vars_map: dict[str, str], css_key: str, fallback: list[str]
) -> list[str]:
    raw = vars_map.get(css_key)
    if not raw:
        return fallback
    resolved = resolve_var(raw, vars_map)
    tokens = re.findall(r"rgba?\([^)]+\)|#[0-9a-fA-F]{6,8}", resolved)
    parsed = [c for t in tokens if (c := parse_css_color(t)) is not None]
    return parsed if len(parsed) >= 2 else fallback


def extract_css_block(html: str, selector: str) -> dict[str, str]:
    pattern = re.escape(selector) + r"\s*\{([^}]*)\}"
    m = re.search(pattern, html, re.S)
    if not m:
        return {}
    out: dict[str, str] = {}
    for line in m.group(1).splitlines():
        vm = re.match(r"\s*(--[a-zA-Z0-9_-]+)\s*:\s*([^;]+);", line)
        if vm:
            out[vm.group(1)] = vm.group(2).strip()
    return out


def resolve_var(val: str, vars_map: dict[str, str], depth: int = 0) -> str:
    if depth > 6 or "var(" not in val:
        return val
    def repl(m: re.Match[str]) -> str:
        key = m.group(1).strip()
        return vars_map.get(key, m.group(0))
    next_val = re.sub(r"var\((--[a-zA-Z0-9_-]+)\)", repl, val)
    return resolve_var(next_val, vars_map, depth + 1)


def color_of(vars_map: dict[str, str], key: str, fallback: str) -> str:
    raw = vars_map.get(key)
    if raw is None:
        return fallback
    resolved = resolve_var(raw, vars_map)
    return parse_css_color(resolved) or fallback


def extract_symbols(html: str) -> list[tuple[str, str, str]]:
    out: list[tuple[str, str, str]] = []
    for m in re.finditer(
        r'<symbol\s+id="i-([^"]+)"\s+viewBox="([^"]+)"\s*>(.*?)</symbol>',
        html,
        re.S,
    ):
        name, view_box, body = m.group(1), m.group(2), m.group(3).strip()
        out.append((name, view_box, body))
    return out




def build_tokens_dart(html: str, digest: str) -> str:
    base = extract_css_block(html, ":root")
    # 仅保留默认纯白极简主题（其余四套已删除，产品决策收敛为单主题）。
    themes = {
        "white": dict(base),
    }
    specs = [
        ("bg", "--bg", "Color(0xFFFFFFFF)"),
        ("bgStage", "--bg-stage", "Color(0xFFF2F3F5)"),
        ("surface", "--surface", "Color(0xFFF7F8FA)"),
        ("surfaceElevated", "--surface-elevated", "Color(0xFFFFFFFF)"),
        ("surfaceSubtle", "--surface-subtle", "Color(0xFFF2F3F5)"),
        ("drawerBg", "--drawer-bg", "Color(0xFFFFFFFF)"),
        ("pixelScreenBg", "--pixel-screen-bg", "Color(0xFFF6F7F9)"),
        ("borderSubtle", "--border-subtle", "Color(0x0B000000)"),
        ("borderSoft", "--border-soft", "Color(0x14000000)"),
        ("borderStrong", "--border-strong", "Color(0x26000000)"),
        ("fg", "--fg", "Color(0xFF111215)"),
        ("fgSecondary", "--fg-secondary", "Color(0xFF4B4F58)"),
        ("fgMuted", "--fg-muted", "Color(0xFF8C919D)"),
        ("fgSubtle", "--fg-subtle", "Color(0xFFB6BBC4)"),
        ("accentBlue", "--accent-blue", "Color(0xFF2563EB)"),
        ("accentBlueSoft", "--accent-blue-soft", "Color(0xFFEFF6FF)"),
        ("accentGreen", "--accent-green", "Color(0xFF10B981)"),
        ("brand", "--zi-brand", "Color(0xFFF26422)"),
        ("onBrand", "--zi-on-brand", "Color(0xFFFFFFFF)"),
        ("brandSoft", "--zi-brand-soft", "Color(0x1FF26422)"),
        ("brandRing", "--zi-brand-ring", "Color(0x57F26422)"),
        ("pillShell", "--zi-pill-shell", "Color(0xFFFFFFFF)"),
        ("dotInactive", "--zi-dot-inactive", "Color(0x381A1412)"),
        ("effortHighText", "--zi-effort-high-text", "Color(0xFFEA580C)"),
        ("effortXHighText", "--zi-effort-xhigh-text", "Color(0xFFE05212)"),
        ("effortGlowHigh", "--zi-effort-glow-high", "Color(0x47F26422)"),
        ("effortGlowXHigh", "--zi-effort-glow-xhigh", "Color(0x66F97316)"),
        ("effortGlowMax", "--zi-effort-glow-max", "Color(0x85F97316)"),
        ("effortGlowUltra", "--zi-effort-glow-ultra", "Color(0x99EA580C)"),
        ("glassBorder", "--lg-border", "Color(0xE0FFFFFF)"),
        ("glassEdge", "--lg-edge", "Color(0x14111215)"),
        ("glassTintActive", "--lg-tint-active", "Color(0x0E111215)"),
        ("composerBg", "--composer-glass-bg", "Color(0x33FFFFFF)"),
        ("composerBgFocus", "--composer-glass-bg-focus", "Color(0x4DFFFFFF)"),
        ("composerGlassRing", "--composer-glass-ring", "Color(0x80FFFFFF)"),
        ("composerBtnBg", "--composer-btn-bg", "Color(0x0F111215)"),
        ("composerBtnHover", "--composer-btn-hover", "Color(0x1B111215)"),
        ("composerBtnBorder", "--composer-btn-border", "Color(0x12111215)"),
        ("bgFade92", "--bg-fade-92", "Color(0xEBFFFFFF)"),
        ("bgFade60", "--bg-fade-60", "Color(0x9EFFFFFF)"),
        ("tileBg", "--tile-bg", "Color(0x8CFFFFFF)"),
        ("filterSelBg", "--filter-sel-bg", "Color(0xDBFFFFFF)"),
        ("catalogSelBorder", "--catalog-sel-border", "Color(0xD1FFFFFF)"),
        ("botHiBorder", "--bot-hi-border", "Color(0x38F26422)"),
        ("warnAmber", "--warn-amber", "Color(0xFFD97706)"),
    ]
    grad_specs = [
        ("glassBgColors", "--lg-bg", ["Color(0x40FFFFFF)", "Color(0x1AFFFFFF)", "Color(0x30F4F7FC)"]),
        ("glassSheetColors", "--lg-sheet-bg", ["Color(0x40FFFFFF)", "Color(0x2EFFFFFF)", "Color(0x38FFF9F4)"]),
        ("glassRimColors", "--lg-rim-grad", ["Color(0xFAFFFFFF)", "Color(0x4DFFFFFF)", "Color(0x33FFFFFF)", "Color(0xE6FFFFFF)"]),
        ("avatarOrbColors", "--avatar-orb-bg", ["Color(0xFFFFFFFF)", "Color(0xFFF5F7FA)", "Color(0xFFEAEEF4)"]),
        ("sheetFogColors", "--sheet-fog-bg", ["Color(0x00FFFFFF)", "Color(0x70FFFFFF)", "Color(0xB3FFFFFF)", "Color(0xCCFFFFFF)"]),
        ("botHiColors", "--bot-hi-bg", ["Color(0xB8FFE0CE)", "Color(0xDBFFF1E8)"]),
        ("catalogSelColors", "--catalog-sel-bg", ["Color(0xBDFFFFFF)", "Color(0x6BFFFFFF)"]),
        ("tier4GradColors", "--tier4-grad", ["Color(0xFFB83B0A)", "Color(0xFFEA580C)", "Color(0xFFF59E0B)", "Color(0xFFEA580C)", "Color(0xFFB83B0A)"]),
        ("tier5GradColors", "--tier5-grad", ["Color(0xFF9A3412)", "Color(0xFFEA580C)", "Color(0xFFFB923C)", "Color(0xFFFED7AA)", "Color(0xFFFB923C)", "Color(0xFFEA580C)", "Color(0xFF9A3412)"]),
    ]

    lines = [
        "// GENERATED BY scripts/sync_mobile_design.py — DO NOT EDIT BY HAND.",
        f"// Source digest: {digest}",
        "import 'package:flutter/widgets.dart';",
        "",
        "enum ZiMobileThemeId { white }",
        "",
        "class ZiMobilePalette {",
        "  const ZiMobilePalette({",
        "    required this.id,",
        "    required this.isDark,",
        "    required this.label,",
    ]
    for field, _, _ in specs:
        lines.append(f"    required this.{field},")
    for field, _, _ in grad_specs:
        lines.append(f"    required this.{field},")
    lines.append("  });")
    lines.append("  final ZiMobileThemeId id;")
    lines.append("  final bool isDark;")
    lines.append("  final String label;")
    for field, _, _ in specs:
        lines.append(f"  final Color {field};")
    for field, _, _ in grad_specs:
        lines.append(f"  final List<Color> {field};")
    lines.append("")
    lines.append("  static ZiMobilePalette of(ZiMobileThemeId id) => switch (id) {")
    lines.append("    ZiMobileThemeId.white => white,")
    lines.append("  };")
    lines.append("")

    labels = {
        "white": ("false", "纯白极简"),
    }
    for name in ("white",):
        is_dark, label = labels[name]
        vmap = themes[name]
        lines.append(f"  static const ZiMobilePalette {name} = ZiMobilePalette(")
        lines.append(f"    id: ZiMobileThemeId.{name},")
        lines.append(f"    isDark: {is_dark},")
        lines.append(f"    label: '{label}',")
        for field, css_key, fb in specs:
            c = color_of(vmap, css_key, fb)
            lines.append(f"    {field}: {c},")
        for field, css_key, fb in grad_specs:
            cols = extract_gradient_colors(vmap, css_key, fb)
            lines.append(f"    {field}: [{', '.join(cols)}],")
        lines.append("  );")
        lines.append("")
    lines.append("}")
    lines.append("")
    return "\n".join(lines)


def build_icons_dart(symbols: list[tuple[str, str, str]], digest: str) -> str:
    lines = [
        "// GENERATED BY scripts/sync_mobile_design.py — DO NOT EDIT BY HAND.",
        f"// Source digest: {digest}",
        "/// 移动端 5 页全量 SVG 图标映射（源自 Open Design 9a88daca 原型）。",
        "const Map<String, String> kMobileSvgIcons = <String, String>{",
    ]
    for name, view_box, body in symbols:
        svg = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}" '
            'fill="none" stroke="currentColor" stroke-width="1.8" '
            f'stroke-linecap="round" stroke-linejoin="round">{body}</svg>'
        )
        escaped = svg.replace("\\", "\\\\").replace("'", "\\'").replace("$", "\\$")
        lines.append(f"  '{name}': '{escaped}',")
    lines.append("};")
    lines.append("")
    return "\n".join(lines)


PORTRAIT_FRAG_SHADER = """#version 460 core
// 1:1 移植自 Open Design 移动端原型 WebGL2 3D 动态形象片元着色器（Flutter Impeller Vulkan/Metal 原生直出）。
#include <flutter/runtime_effect.glsl>

uniform vec2 uSize;
uniform vec2 uTilt;
uniform vec2 uGaze;
uniform float uBlinkL;
uniform float uBlinkR;
uniform float uHappy;
uniform float uBrowL;
uniform float uBrowR;
uniform float uMouthOpen;
uniform float uSmile;
uniform float uConfused;
uniform vec3 uRimColor;
uniform float uAura;
uniform sampler2D uTex;

out vec4 fragColor;

const vec2 EX = vec2(0.9856, -0.1693);
const vec2 EY = vec2(0.1693, 0.9856);
const vec2 CL = vec2(0.372, 0.525);
const vec2 CR = vec2(0.634, 0.480);
const vec2 CM = vec2(0.537, 0.707);

float invStep(float lo, float hi, float x) {
  return 1.0 - smoothstep(lo, hi, x);
}

float sampleDepth(vec2 uv) {
  vec2 d = uv - vec2(0.505, 0.515);
  float fx = dot(d, EX);
  float fy = dot(d, EY);
  float cr = length(vec2(fx / 0.260, fy / 0.290));
  float dep = 0.22 + 0.52 * sqrt(max(0.0, 1.0 - min(1.0, cr * cr)));
  dep += 0.18 * exp(-(fx * fx) / 0.0018 - ((fy - 0.095) * (fy - 0.095)) / 0.009);
  float ax = abs(fx) - 0.115;
  dep += 0.09 * exp(-(ax * ax) / 0.0060 - ((fy - 0.082) * (fy - 0.082)) / 0.0050);
  dep -= 0.055 * (exp(-dot(uv - CL, uv - CL) / 0.0018) + exp(-dot(uv - CR, uv - CR) / 0.0018));
  dep += 0.08 * invStep(-0.24, -0.04, fy) * exp(-(fx * fx) / 0.048);
  vec2 db = uv - vec2(0.71, 0.77);
  dep += 0.18 * exp(-dot(db, db) / 0.014);
  dep -= 0.15 * smoothstep(0.17, 0.30, fy);
  return clamp(dep, 0.05, 1.0);
}

vec4 evalEye(
  vec2 puv,
  vec2 center,
  float rx,
  float ry,
  float blinkVal,
  vec2 skinAnchor,
  out float lidBlend,
  out vec3 lidRgb,
  out float lashAlpha
) {
  vec2 d = puv - center;
  float lx = dot(d, EX);
  float ly = dot(d, EY);
  float nx = lx / rx;
  float ny = ly / ry;
  float r2 = nx * nx + ny * ny;

  lidBlend = 0.0;
  lidRgb = vec3(0.0);
  lashAlpha = 0.0;
  if (r2 >= 1.12) return vec4(puv, 0.0, 0.0);

  float wEye = invStep(0.30, 1.12, r2);
  float wGaze = invStep(0.15, 0.76, r2) * (1.0 - blinkVal * 0.85);
  vec2 gazeShift = (uGaze.x * 0.0082 * EX + uGaze.y * 0.0052 * EY) * wGaze;
  float happyPush = uHappy * 0.0085 * smoothstep(-0.1, 0.7, ny) * wEye;
  float yShut = 0.004 + 0.005 * (nx * nx) - 0.004 * uHappy;
  float lidY = mix(-ry * 1.15, yShut, blinkVal);

  vec2 outUv = puv - gazeShift + EY * happyPush;
  if (blinkVal > 0.01) {
    float comp = mix(1.0, 0.72, blinkVal);
    outUv -= EY * (blinkVal * 0.005 * smoothstep(lidY, max(lidY + 0.002, ry), ly) * comp);
    float aboveLid = invStep(lidY - 0.0022, lidY + 0.0032, ly);
    float sideFade = invStep(0.36, 1.05, r2);
    lidBlend = aboveLid * sideFade * smoothstep(0.02, 0.14, blinkVal);
    vec3 topSkin = texture(uTex, skinAnchor).rgb;
    vec3 shadeSkin = topSkin * vec3(0.95, 0.91, 0.89);
    lidRgb = mix(topSkin, shadeSkin, smoothstep(-0.020, 0.012, ly));
    float lashCurve = lidY + 0.0022 * (nx * nx) - 0.0025 * uHappy * (1.0 - nx * nx);
    float distLash = abs(ly - lashCurve);
    float taper = invStep(0.42, 1.0, abs(nx));
    lashAlpha = invStep(0.0016, 0.0048, distLash) * taper * smoothstep(0.18, 0.48, blinkVal);
  }
  return vec4(outUv, wEye, 1.0);
}

void main() {
  vec2 vUv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float d0 = sampleDepth(vUv);
  vec2 puvRaw = vUv - uTilt * (d0 - 0.36) * 0.024;
  float inBounds = step(0.001, puvRaw.x) * step(puvRaw.x, 0.999) * step(0.001, puvRaw.y) * step(puvRaw.y, 0.999);
  vec2 puv = clamp(puvRaw, 0.001, 0.999);

  float eps = 0.0045;
  float dX = sampleDepth(puv + vec2(eps, 0.0)) - sampleDepth(puv - vec2(eps, 0.0));
  float dY = sampleDepth(puv + vec2(0.0, eps)) - sampleDepth(puv - vec2(0.0, eps));
  vec3 N = normalize(vec3(-dX * 2.4, -dY * 2.4, 1.0));

  vec2 uvSample = puv;
  if (abs(uBrowL) > 0.01 || abs(uBrowR) > 0.01) {
    vec2 dBL = puv - vec2(0.369, 0.448);
    vec2 nBL = vec2(dot(dBL, EX) / 0.062, dot(dBL, EY) / 0.022);
    vec2 dBR = puv - vec2(0.613, 0.408);
    vec2 nBR = vec2(dot(dBR, EX) / 0.066, dot(dBR, EY) / 0.022);
    float wBL = invStep(0.2, 1.1, dot(nBL, nBL));
    float wBR = invStep(0.2, 1.1, dot(nBR, nBR));
    uvSample += EY * (uBrowL * 0.0075 * wBL + uBrowR * 0.0075 * wBR);
  }

  float lidBlendL = 0.0;
  float lashAlphaL = 0.0;
  vec3 lidRgbL = vec3(0.0);
  vec4 eyeResL = evalEye(uvSample, CL, 0.056, 0.032, uBlinkL, vec2(0.366, 0.485), lidBlendL, lidRgbL, lashAlphaL);
  if (eyeResL.w > 0.5) uvSample = eyeResL.xy;

  float lidBlendR = 0.0;
  float lashAlphaR = 0.0;
  vec3 lidRgbR = vec3(0.0);
  vec4 eyeResR = evalEye(uvSample, CR, 0.052, 0.030, uBlinkR, vec2(0.628, 0.442), lidBlendR, lidRgbR, lashAlphaR);
  if (eyeResR.w > 0.5) uvSample = eyeResR.xy;

  vec2 dm = puv - CM;
  float mlx = dot(dm, EX);
  float mly = dot(dm, EY);
  float mnx = mlx / 0.056;
  float mr2 = mnx * mnx + (mly / 0.022) * (mly / 0.022);
  float wMouth = invStep(0.25, 1.2, mr2);
  if (wMouth > 0.001) {
    float smileLift = (mnx * mnx) * 0.0046 * uSmile;
    float puzzledTilt = mnx * 0.0028 * uConfused;
    float speakDrop = uMouthOpen * 0.0055 * smoothstep(-0.004, 0.012, mly) * (1.0 - min(1.0, abs(mnx)));
    uvSample += EY * ((smileLift + puzzledTilt - speakDrop) * wMouth);
  }

  vec4 tex = texture(uTex, clamp(uvSample, 0.001, 0.999));
  vec3 col = tex.rgb;
  if (lidBlendL > 0.001) col = mix(col, lidRgbL, lidBlendL);
  if (lashAlphaL > 0.001) col = mix(col, vec3(0.35, 0.19, 0.11), lashAlphaL * 0.92);
  if (lidBlendR > 0.001) col = mix(col, lidRgbR, lidBlendR);
  if (lashAlphaR > 0.001) col = mix(col, vec3(0.35, 0.19, 0.11), lashAlphaR * 0.92);

  if (uMouthOpen > 0.04) {
    float openH = 0.0052 * uMouthOpen;
    float mOpenR = (mlx * mlx) / (0.023 * 0.023) + ((mly - 0.002) * (mly - 0.002)) / (openH * openH + 0.00001);
    float openAlpha = (1.0 - smoothstep(0.45, 1.05, mOpenR)) * smoothstep(0.04, 0.25, uMouthOpen);
    col = mix(col, vec3(0.77, 0.42, 0.37), openAlpha * 0.85);
  }

  if (uHappy > 0.02) {
    vec2 dFace = puv - vec2(0.505, 0.515);
    float fx = dot(dFace, EX);
    float fy = dot(dFace, EY);
    float blush = exp(-((abs(fx) - 0.125) * (abs(fx) - 0.125)) / 0.0038 - ((fy - 0.078) * (fy - 0.078)) / 0.0024);
    col = mix(col, vec3(1.0, 0.67, 0.58), blush * 0.22 * uHappy);
  }

  vec3 L = normalize(vec3(-0.32 + uTilt.x * 0.95, -0.45 + uTilt.y * 0.95, 0.88));
  float diff = dot(N, L) * 0.5 + 0.5;
  col *= mix(0.88, 1.005, diff);

  vec3 V = vec3(0.0, 0.0, 1.0);
  vec3 H = normalize(L + V);
  float skinLum = dot(tex.rgb, vec3(0.299, 0.587, 0.114));
  float skinGuard = invStep(0.58, 0.84, skinLum);
  float spec = pow(max(dot(N, H), 0.0001), 36.0) * 0.055 * skinGuard;
  float fresnel = pow(max(1.0 - max(N.z, 0.0), 0.0001), 3.2);
  col += vec3(1.0, 0.95, 0.90) * spec;
  col += uRimColor * (fresnel * 0.14 * min(1.2, uAura));
  col = pow(clamp(col, 0.0, 1.0), vec3(1.035));

  fragColor = vec4(col * tex.a, tex.a) * inBounds;
}
"""


def write_or_check(path: Path, content: str, check: bool) -> bool:
    if check:
        return path.exists() and path.read_text(encoding="utf-8") == content
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8", newline="\n")
    return True


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, default=None, help="外部 Open Design 移动端原型目录（也可通过 OPEN_DESIGN_MOBILE_DIR 指定）")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()

    src = args.source or resolve_mobile_source()
    if src is None:
        if args.check:
            print("Mobile design sync skipped: external Open Design directory not configured.")
            return 0
        raise SystemExit("Mobile Open Design directory not configured. Pass --source <dir> or set OPEN_DESIGN_MOBILE_DIR.")
    html_path = src / "index.html"
    if not html_path.exists():
        raise SystemExit(f"Mobile Open Design prototype not found: {html_path}")
    html = html_path.read_text(encoding="utf-8")
    digest = hashlib.sha256(html.encode("utf-8")).hexdigest()[:12]
    symbols = extract_symbols(html)

    tokens_dart = build_tokens_dart(html, digest)
    icons_dart = build_icons_dart(symbols, digest)

    targets = [
        (MOBILE_DIR / "lib" / "theme" / "mobile_design_tokens.g.dart", tokens_dart),
        (MOBILE_DIR / "lib" / "theme" / "mobile_icons.g.dart", icons_dart),
        (MOBILE_DIR / "shaders" / "zi_portrait.frag", PORTRAIT_FRAG_SHADER),
    ]
    ok = True
    for path, content in targets:
        if not write_or_check(path, content, args.check):
            print(f"OUT OF SYNC: {path}")
            ok = False

    assets_src = src / "assets"
    assets_dst = MOBILE_DIR / "assets" / "images"
    if not args.check and assets_src.exists():
        assets_dst.mkdir(parents=True, exist_ok=True)
        for fname in ASSET_FILES:
            src = assets_src / fname
            if src.exists():
                shutil.copy2(src, assets_dst / fname)

    if not ok:
        return 1
    print(f"Synced mobile design ({len(symbols)} SVG icons, 5 themes, zi_portrait.frag, digest={digest})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
