#!/usr/bin/env python3
"""Genera el icono de Ritmia sin binarios en el repo y sin dependencias.

Solo stdlib (zlib/struct/binascii): PIL no esta garantizado en los runners
de GitHub, asi que el PNG se escribe a mano, el ICO embebe PNGs (formato
aceptado desde Windows Vista, y por Inno Setup 6) y el ICNS es el
contenedor clasico con PNGs embebidos por tamano.

Uso:
    python3 scripts/generar-iconos.py [--out-dir packaging/generated]

Salidas en --out-dir: icon.png (512), icon.ico, icon.icns y
icon-<tamano>.png para cada tamano generado. Nada de esto se commitea:
lo genera el CI (y build-local) justo antes de empaquetar.
"""

import argparse
import binascii
import struct
import zlib
from pathlib import Path

# Paleta Ritmia: fondo oscuro azulado, carriles de notas cayendo y
# pads de colores (verde/naranja/morado/cian, como el feedback de timing).
BG = (18, 16, 38, 255)        # #121026
BG_EDGE = (43, 32, 92, 255)   # #2B205C borde
LANE = (32, 28, 64, 255)      # carril
LANE_LINE = (72, 60, 140, 255)
PADS = [
    (46, 204, 113, 255),      # verde  (perfecto)
    (255, 159, 67, 255),      # naranja (cerca)
    (155, 89, 255, 255),      # morado
    (64, 196, 255, 255),      # cian
]
WHITE = (245, 245, 255, 255)


def _inside_rounded(x, y, size, radius, inset):
    """True si (x, y) esta dentro del cuadrado redondeado con margen inset."""
    lo = inset
    hi = size - 1 - inset
    if x < lo or x > hi or y < lo or y > hi:
        return False
    cx = min(max(x, lo + radius), hi - radius)
    cy = min(max(y, lo + radius), hi - radius)
    return (x - cx) ** 2 + (y - cy) ** 2 <= radius ** 2


def render(size):
    """Devuelve filas RGBA (lista de bytearray) del icono a `size` px."""
    s = float(size)
    radius = max(2, int(s * 0.20))
    border = max(1, int(s * 0.035))
    # 4 carriles verticales centrados, con hueco entre ellos.
    lanes_x0 = s * 0.16
    lane_w = s * 0.145
    lane_gap = s * 0.045
    lanes_top = s * 0.14
    lanes_bottom = s * 0.86
    # Notas cayendo: (carril, centro_y_relativo, alto_relativo)
    notes = [(0, 0.34, 0.10), (1, 0.55, 0.10), (2, 0.28, 0.10), (3, 0.66, 0.10)]
    # Linea de golpe (hit line) y pads sobre ella.
    hit_y = s * 0.78
    pad_h = s * 0.085

    rows = []
    for y in range(size):
        row = bytearray()
        for x in range(size):
            if not _inside_rounded(x, y, size, radius, 0):
                px = (0, 0, 0, 0)
            elif not _inside_rounded(x, y, size, radius, border):
                px = BG_EDGE
            else:
                px = BG
                # Carriles
                for i in range(4):
                    lx0 = lanes_x0 + i * (lane_w + lane_gap)
                    lx1 = lx0 + lane_w
                    if lx0 <= x < lx1 and lanes_top <= y < lanes_bottom:
                        px = LANE
                        if x < lx0 + max(1.0, s * 0.006) or x >= lx1 - max(1.0, s * 0.006):
                            px = LANE_LINE
                        break
                # Notas
                for lane, cy_rel, h_rel in notes:
                    lx0 = lanes_x0 + lane * (lane_w + lane_gap)
                    lx1 = lx0 + lane_w
                    ny0 = s * cy_rel - s * h_rel / 2
                    ny1 = s * cy_rel + s * h_rel / 2
                    inset = lane_w * 0.12
                    if lx0 + inset <= x < lx1 - inset and ny0 <= y < ny1:
                        px = PADS[lane]
                        # Brillo superior de la nota.
                        if y < ny0 + (ny1 - ny0) * 0.35:
                            px = tuple(min(255, c + 45) for c in PADS[lane][:3]) + (255,)
                        break
                # Linea de golpe
                if abs(y - hit_y) <= max(1.0, s * 0.008) and lanes_x0 - s * 0.03 <= x < lanes_x0 + 4 * lane_w + 3 * lane_gap + s * 0.03:
                    px = WHITE
                # Pads sobre la linea
                for i in range(4):
                    lx0 = lanes_x0 + i * (lane_w + lane_gap)
                    lx1 = lx0 + lane_w
                    inset = lane_w * 0.08
                    if lx0 + inset <= x < lx1 - inset and hit_y - pad_h / 2 <= y < hit_y + pad_h / 2:
                        px = PADS[i]
                        break
            row.extend(px)
        rows.append(row)
    return rows


def png_bytes(size):
    """Codifica el icono a PNG RGBA con solo zlib/struct."""
    rows = render(size)
    raw = b"".join(b"\x00" + bytes(r) for r in rows)  # filtro 0 por fila

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", binascii.crc32(tag + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # 8-bit RGBA
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def ico_bytes(pngs):
    """ICO con PNGs embebidos. pngs: dict tamano -> bytes PNG (<=256)."""
    sizes = sorted(pngs)
    header = struct.pack("<HHH", 0, 1, len(sizes))
    offset = len(header) + 16 * len(sizes)
    entries = b""
    blobs = b""
    for size in sizes:
        data = pngs[size]
        dim = 0 if size >= 256 else size  # 0 significa 256 en ICO
        entries += struct.pack(
            "<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset
        )
        blobs += data
        offset += len(data)
    return header + entries + blobs


# Tipos ICNS modernos con PNG embebido: tipo -> tamano en px.
ICNS_TYPES = {
    b"ic11": 32,    # 16@2x
    b"ic12": 64,    # 32@2x
    b"ic07": 128,
    b"ic13": 256,   # 128@2x
    b"ic08": 256,
    b"ic14": 512,   # 256@2x
    b"ic09": 512,
    b"ic10": 1024,  # 512@2x
}


def icns_bytes(pngs):
    body = b""
    for tag, size in ICNS_TYPES.items():
        data = pngs[size]
        body += tag + struct.pack(">I", len(data) + 8) + data
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        default="packaging/generated",
        help="carpeta de salida (defecto: packaging/generated)",
    )
    args = parser.parse_args()
    out = Path(args.out_dir)
    out.mkdir(parents=True, exist_ok=True)

    sizes = [16, 24, 32, 48, 64, 128, 256, 512, 1024]
    pngs = {}
    for size in sizes:
        pngs[size] = png_bytes(size)
        (out / f"icon-{size}.png").write_bytes(pngs[size])
    (out / "icon.png").write_bytes(pngs[512])
    (out / "icon.ico").write_bytes(ico_bytes({s: pngs[s] for s in sizes if s <= 256}))
    (out / "icon.icns").write_bytes(icns_bytes(pngs))
    for name in ("icon.png", "icon.ico", "icon.icns"):
        print(f"{out / name}  {(out / name).stat().st_size} bytes")


if __name__ == "__main__":
    main()
