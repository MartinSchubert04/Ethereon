"""Genera src/config/schemes_gen.rs: los esquemas de colores que vienen adentro de Etherm.

- Los de Ethereon (apps/ethereon/scripts/termschemes.json, la misma lista de Settings -> Terminal ->
  Colors), asi Ethereon y Etherm tienen los mismos.
- Una copia de las paletas de athanor (~/.config/athanor/palettes.json): Etherm las lee en vivo
  (`athanor:<nombre>`); la copia solo se usa si ese archivo no esta.

Como pasa cada esquema a la paleta de Etherm (config::Palette):
- seleccion: Ethereon la pinta translucida encima del fondo (#rrggbbaa); Etherm mezcla la seleccion
  al 55 % (view.rs). Se guarda el gris que, mezclado al 55 % sobre el fondo, da el mismo color.
- dim y accent (textos secundarios y acento de Etherm): las proporciones del tema neovim de
  Ethereon respecto de fondo y letra (--text-3 = 43 %, --accent = 98 %), las mismas de chrome.rs.

Correr con: python apps/etherm/scripts/gen-schemes.py [--athanor RUTA]
"""
import json
import math
import pathlib
import re
import sys
import unicodedata

here = pathlib.Path(__file__).resolve().parent
src = here.parent.parent / "ethereon" / "scripts" / "termschemes.json"
out = here.parent / "src" / "config" / "schemes_gen.rs"
athanor = pathlib.Path.home() / ".config" / "athanor" / "palettes.json"
if "--athanor" in sys.argv:
    athanor = pathlib.Path(sys.argv[sys.argv.index("--athanor") + 1])


def slug(name: str) -> str:
    plain = unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode()
    return re.sub(r"[^a-z0-9]+", "-", plain.lower()).strip("-")


def rgb(h: str) -> int:
    return int(h.strip().lstrip("#")[:6], 16)


def chan(c: int, s: int) -> int:
    return (c >> s) & 255


def rnd(v: float) -> int:
    # Como f32::round de Rust (lejos del cero), no el redondeo bancario de Python.
    return int(math.floor(v + 0.5))


def mix(a: int, b: int, t: float) -> int:
    return sum(rnd(chan(a, s) + (chan(b, s) - chan(a, s)) * t) << s for s in (16, 8, 0))


def selection(bg: int, sel: str) -> int:
    h = sel.strip().lstrip("#")
    a = int(h[6:8], 16) / 255 if len(h) == 8 else 1.0
    c = rgb(sel)
    res = 0
    for s in (16, 8, 0):
        want = chan(bg, s) + (chan(c, s) - chan(bg, s)) * a
        v = chan(bg, s) + (want - chan(bg, s)) / 0.55
        res |= max(0, min(255, rnd(v))) << s
    return res


def lit(v: int) -> str:
    return f"0x{v:06X}"


def entry(sid, name, light, bg, fg, cursor, sel, dim, accent, ansi) -> str:
    colors = ", ".join(lit(c) for c in ansi)
    return (
        f"    Builtin {{ id: {json.dumps(sid)}, name: {json.dumps(name, ensure_ascii=False)}, light: {str(light).lower()}, "
        f"bg: {lit(bg)}, fg: {lit(fg)}, cursor: {lit(cursor)}, selection: {lit(sel)}, dim: {lit(dim)}, accent: {lit(accent)}, "
        f"ansi: [{colors}] }},"
    )


schemes = json.loads(src.read_text(encoding="utf-8"))
lines = []
seen = set()
for s in schemes:
    sid = slug(s["name"])
    assert sid not in seen, f"repetido: {sid}"
    seen.add(sid)
    assert len(s["ansi"]) == 16
    bg, fg = rgb(s["background"]), rgb(s["foreground"])
    lines.append(entry(sid, s["name"], bool(s["light"]), bg, fg, rgb(s["cursor"]), selection(bg, s["selection"]), mix(bg, fg, 0.43), mix(bg, fg, 0.98), [rgb(c) for c in s["ansi"]]))

ath = []
if athanor.exists():
    pals = json.loads(athanor.read_text(encoding="utf-8"))
    for key, p in pals.items():
        # Como config.rs con la paleta de athanor: cursor en el activo, seleccion en el atenuado.
        ath.append(entry(f"athanor:{key}", p.get("label", key), bool(p.get("light", False)), rgb(p["bg"]), rgb(p["fg"]), rgb(p["active"]), rgb(p["dim"]), rgb(p["dim"]), rgb(p["active"]), [rgb(c) for c in p["ansi"][:16]]))
else:
    print(f"aviso: no esta {athanor}; sin copia de las paletas de athanor", file=sys.stderr)

text = (
    "// GENERADO por apps/etherm/scripts/gen-schemes.py: no editar a mano.\n"
    "// Fuentes: apps/ethereon/scripts/termschemes.json y ~/.config/athanor/palettes.json.\n\n"
    "use super::schemes::Builtin;\n\n"
    "/// Los esquemas de la terminal de Ethereon (Settings -> Terminal -> Colors).\n"
    "pub static TERMSCHEMES: &[Builtin] = &[\n" + "\n".join(lines) + "\n];\n\n"
    "/// Copia de las paletas de athanor, para cuando `palettes.json` no esta (se leen en vivo).\n"
    "pub static ATHANOR: &[Builtin] = &[\n" + "\n".join(ath) + ("\n" if ath else "") + "];\n"
)
out.write_text(text, encoding="utf-8", newline="\n")
print(f"{out}: {len(lines)} esquemas, {len(ath)} paletas de athanor")
