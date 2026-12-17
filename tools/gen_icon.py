"""Zero-dependency supersampled SDF vector renderer for GlassBar's Windows 11 Fluent icon.

Generates:
  - assets/glassbar.ico          (multi-size: 16, 24, 32, 48, 64, 256 px, crisp HiDPI RGBA)
  - assets/glassbar-preview.png  (512x512 preview for visual inspection)
"""
import math
import os
import struct
import zlib

OUT_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "assets")


def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return lo if v < lo else (hi if v > hi else v)


def smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = clamp((x - edge0) / (edge1 - edge0))
    return t * t * (3.0 - 2.0 * t)


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def sd_rounded_box(px: float, py: float, bx: float, by: float, r: float) -> float:
    qx = abs(px) - bx + r
    qy = abs(py) - by + r
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


def blend_over(dst, src):
    """Standard Porter-Duff src-over-dst in straight alpha (0..1 floats)."""
    sr, sg, sb, sa = src
    dr, dg, db, da = dst
    out_a = sa + da * (1.0 - sa)
    if out_a <= 1e-6:
        return (0.0, 0.0, 0.0, 0.0)
    inv = 1.0 / out_a
    return (
        (sr * sa + dr * da * (1.0 - sa)) * inv,
        (sg * sa + dg * da * (1.0 - sa)) * inv,
        (sb * sa + db * da * (1.0 - sa)) * inv,
        out_a,
    )


def sample_icon(u: float, v: float):
    """Evaluates GlassBar icon color at normalized coords u, v in [-1, 1]."""
    # Outer modern Win11 squircle container
    d_outer = sd_rounded_box(u, v, 0.88, 0.88, 0.28)
    aa = 0.012
    outer_cov = 1.0 - smoothstep(-aa, aa, d_outer)
    if outer_cov <= 0.0:
        return (0.0, 0.0, 0.0, 0.0)

    # 1. Deep twilight oceanic glass backdrop gradient
    t_diag = clamp((u + 1.0) * 0.35 + (v + 1.0) * 0.35)
    bg_r = lerp(0.055, 0.035, t_diag)
    bg_g = lerp(0.115, 0.255, t_diag)
    bg_b = lerp(0.245, 0.455, t_diag)

    # Ambient luminous aurora glow behind frosted glass (top-right cyan + lower-left sapphire-violet)
    d_glow1 = math.hypot(u - 0.36, v + 0.34)
    g1 = math.exp(-d_glow1 * d_glow1 * 3.1)
    bg_r += 0.14 * g1
    bg_g += 0.62 * g1
    bg_b += 0.86 * g1

    d_glow2 = math.hypot(u + 0.42, v - 0.12)
    g2 = math.exp(-d_glow2 * d_glow2 * 2.8)
    bg_r += 0.26 * g2
    bg_g += 0.22 * g2
    bg_b += 0.72 * g2

    col = (clamp(bg_r), clamp(bg_g), clamp(bg_b), outer_cov)

    # 2. Diagonal translucent crystal prism sheen across upper desktop area
    sheen_dist = abs((u * 0.72 + v * 0.69) + 0.18)
    sheen = (1.0 - smoothstep(0.05, 0.42, sheen_dist)) * 0.16 * outer_cov
    col = blend_over(col, (0.72, 0.93, 1.0, sheen))

    # 3. Floating translucent prism diamond / window emblem in upper glass field
    # Clean minimalist glass card hinting at desktop wallpaper seen through frosted glass
    d_card = sd_rounded_box(u, v + 0.20, 0.50, 0.32, 0.13)
    card_cov = (1.0 - smoothstep(-aa, aa, d_card)) * outer_cov
    if card_cov > 0.0:
        # Soft frosted card fill
        card_a = (0.14 + 0.08 * clamp(1.0 - (v + 0.52) * 1.4)) * card_cov
        col = blend_over(col, (0.75, 0.92, 1.0, card_a))
        # Crisp top specular rim on floating glass card
        rim = (1.0 - smoothstep(0.0, 0.032, abs(d_card))) * card_cov
        rim_top = clamp(0.85 - (v + 0.20) * 1.3, 0.20, 1.0)
        col = blend_over(col, (0.88, 0.97, 1.0, rim * 0.42 * rim_top))

    # 4. Soft drop shadow beneath floating glass taskbar capsule
    d_tb_shadow = sd_rounded_box(u, v - 0.50, 0.68, 0.165, 0.11)
    sh_cov = (1.0 - smoothstep(-0.02, 0.13, d_tb_shadow)) * 0.38 * outer_cov
    col = blend_over(col, (0.01, 0.04, 0.10, sh_cov))

    # 5. Hero element: Floating Frosted Glass Taskbar Capsule
    tb_y = 0.46
    d_tb = sd_rounded_box(u, v - tb_y, 0.68, 0.165, 0.11)
    tb_cov = (1.0 - smoothstep(-aa, aa, d_tb)) * outer_cov
    if tb_cov > 0.0:
        # Frosted translucent cyan-white glass surface
        tb_grad = clamp((v - (tb_y - 0.165)) / 0.33)
        fr = lerp(0.86, 0.52, tb_grad)
        fg = lerp(0.96, 0.84, tb_grad)
        fb = lerp(1.00, 0.98, tb_grad)
        fa = lerp(0.50, 0.34, tb_grad) * tb_cov
        col = blend_over(col, (fr, fg, fb, fa))

        # Crisp white specular top bevel on the glass taskbar capsule
        tb_rim = (1.0 - smoothstep(0.0, 0.028, abs(d_tb))) * tb_cov
        tb_top_bias = clamp(1.0 - (v - (tb_y - 0.165)) * 4.5, 0.25, 1.0)
        col = blend_over(col, (1.0, 1.0, 1.0, tb_rim * 0.78 * tb_top_bias))

    # 6. Three crisp centered taskbar app glyphs inside the frosted capsule
    glyphs = [
        (-0.24, (0.28, 0.84, 1.00)),   # luminous sky-cyan (Start / Glass)
        (0.00, (1.00, 1.00, 1.00)),    # pure white active app
        (0.24, (0.64, 0.74, 1.00)),    # soft periwinkle-indigo
    ]
    for gx, (gr, gg, gb) in glyphs:
        d_g = sd_rounded_box(u - gx, v - (tb_y - 0.008), 0.072, 0.072, 0.026)
        g_cov = (1.0 - smoothstep(-aa, aa, d_g)) * outer_cov
        if g_cov > 0.0:
            col = blend_over(col, (gr, gg, gb, 0.96 * g_cov))

    # Active indicator pill under center taskbar icon
    d_ind = sd_rounded_box(u, v - (tb_y + 0.105), 0.085, 0.018, 0.015)
    ind_cov = (1.0 - smoothstep(-aa * 0.8, aa * 0.8, d_ind)) * outer_cov
    if ind_cov > 0.0:
        col = blend_over(col, (0.42, 0.92, 1.0, 0.98 * ind_cov))

    # 7. Outer beveled glass rim highlight around the whole squircle
    outer_rim = (1.0 - smoothstep(0.0, 0.036, abs(d_outer + 0.018))) * outer_cov
    rim_light = clamp(0.95 - (u + v) * 0.45, 0.22, 1.0)
    col = blend_over(col, (0.82, 0.95, 1.0, outer_rim * 0.52 * rim_light))

    return col


def render_rgba(size: int, ss: int = 4) -> bytes:
    """Renders `size x size` RGBA8 bytes using `ss x ss` supersampling."""
    out = bytearray(size * size * 4)
    inv_ss2 = 1.0 / (ss * ss)
    idx = 0
    for y in range(size):
        for x in range(size):
            ar = ag = ab = aa = 0.0
            for sy in range(ss):
                v = ((y + (sy + 0.5) / ss) / size) * 2.0 - 1.0
                for sx in range(ss):
                    u = ((x + (sx + 0.5) / ss) / size) * 2.0 - 1.0
                    r, g, b, a = sample_icon(u, v)
                    # Premultiplied accumulation for clean alpha anti-aliasing
                    ar += r * a
                    ag += g * a
                    ab += b * a
                    aa += a
            aa *= inv_ss2
            if aa > 1e-6:
                r = clamp((ar * inv_ss2) / aa)
                g = clamp((ag * inv_ss2) / aa)
                b = clamp((ab * inv_ss2) / aa)
            else:
                r = g = b = 0.0
            out[idx] = int(round(r * 255.0))
            out[idx + 1] = int(round(g * 255.0))
            out[idx + 2] = int(round(b * 255.0))
            out[idx + 3] = int(round(clamp(aa) * 255.0))
            idx += 4
    return bytes(out)


def encode_png(width: int, height: int, rgba: bytes) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)  # Filter type 0 (None)
        raw.extend(rgba[y * stride : (y + 1) * stride])

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw), 9)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", idat)
        + chunk(b"IEND", b"")
    )


def encode_ico(frames: list[tuple[int, bytes]]) -> bytes:
    """Encodes multi-size PNG-backed Windows Vista+ ICO file."""
    count = len(frames)
    header = struct.pack("<HHH", 0, 1, count)
    entries = bytearray()
    payloads = bytearray()
    offset = 6 + count * 16
    for size, png_data in frames:
        dim = 0 if size >= 256 else size
        entries.extend(
            struct.pack(
                "<BBBBHHII",
                dim,
                dim,
                0,
                0,
                1,
                32,
                len(png_data),
                offset,
            )
        )
        payloads.extend(png_data)
        offset += len(png_data)
    return header + bytes(entries) + bytes(payloads)


def main():
    os.makedirs(OUT_DIR, exist_ok=True)
    sizes = [16, 24, 32, 48, 64, 256]
    frames = []
    for sz in sizes:
        ss = 4 if sz <= 64 else 2
        rgba = render_rgba(sz, ss=ss)
        png = encode_png(sz, sz, rgba)
        frames.append((sz, png))
        print(f"Rendered {sz}x{sz} ({len(png)} bytes PNG)")

    ico_path = os.path.join(OUT_DIR, "glassbar.ico")
    with open(ico_path, "wb") as f:
        f.write(encode_ico(frames))
    print(f"Wrote {ico_path}")

    # Also write crisp 256x256 preview PNG for inspection
    preview_path = os.path.join(OUT_DIR, "glassbar-preview.png")
    with open(preview_path, "wb") as f:
        f.write(frames[-1][1])
    print(f"Wrote {preview_path}")


if __name__ == "__main__":
    main()
