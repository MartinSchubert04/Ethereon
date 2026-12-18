"""Pasa diseños de Etherm de buscar las celdas marca del cover en cada cuadro (`scan_marks` + `locate()`)
a usar donde quedo el cover que ya calcula Etherm (`CoverOn`, `CoverRect`, `CoverLayout`, desde 0.19;
docs/etherm-designs.md, "Where the cover is").

    python -I migrate-cover-api.py <carpeta de diseños> <carpeta de salida> [--names a,b,c]

- La carpeta de entrada solo se lee. Cada diseño se copia a la de salida y ahi se cambian los `.hlsl`
  que tienen el bloque de siempre (el que copiaron todos los diseños de las marcas).
- `scan_marks` queda vacia y `locate()` lee lo que dice Etherm. Un `update` que usaba 256 hilos solo
  para buscar (`if (id != 0) return;` justo despues) pasa a uno.
- Lo de antes queda en el `#else` de `#ifdef ETHERM_COVER`: el diseño migrado anda igual en un Etherm
  sin esos globales (0.18 y antes), que no define `ETHERM_COVER` y sigue buscando las marcas.
- Un archivo ya migrado (nombra `ETHERM_COVER`) o sin el bloque queda como esta. Uno con el bloque
  cambiado a mano (otro tamaño del dibujo) se avisa y no se toca.
"""

import re
import shutil
import sys
from pathlib import Path

INICIO = re.compile(r"^groupshared uint MarkFirst, MarkLast, MarkWide;\s*$", re.M)
LOCATE = re.compile(r"^void locate\(out float4 h, out float2 cell\) \{\s*$", re.M)
# El tamaño del dibujo en celdas para cada juego de marcas: las mismas constantes que el `locate()` viejo.
VIEJO_H = "h = float4(Grid.x, last - (row1 - 1) * cell.y, (wide ? 104 : 64) * cell.x, 40 * cell.y);"

NUEVO = """\
// Etherm 0.19+: where the cover is comes from Etherm, computed once per change of the grid
// (CoverOn, CoverRect, CoverLayout; docs/etherm-designs.md, "Where the cover is"). No scan per frame.
void scan_marks(uint id, uint threads) {}
void locate(out float4 h, out float2 cell) {
    cell = told();
    h = 0;
    if (CoverOn == 0) return;
    h = float4(CoverRect.x, CoverRect.y, (CoverLayout == 0 ? 104 : 64) * cell.x, 40 * cell.y);
}
"""

HILOS = re.compile(
    r"^\[numthreads\(256, 1, 1\)\] void update\(uint (\w+) : SV_GroupIndex\) \{\n"
    r"(    scan_marks\(\1, 256\);\n    if \(\1 != 0\) return;\n)",
    re.M,
)


def migrar(texto: str) -> tuple[str, list[str]]:
    """El texto migrado y lo que se hizo (vacio: nada que migrar)."""
    if "ETHERM_COVER" in texto:
        return texto, []
    m = INICIO.search(texto)
    if not m:
        return texto, []
    loc = LOCATE.search(texto, m.end())
    if not loc:
        raise ValueError("scan_marks sin locate()")
    fin = texto.find("\n}\n", loc.end())
    if fin < 0:
        raise ValueError("locate() no termina")
    fin += 3
    viejo = texto[m.start():fin]
    if VIEJO_H not in viejo:
        raise ValueError("locate() no es el de siempre (otro tamaño del dibujo?)")
    hecho = ["locate"]
    texto = texto[:m.start()] + "#ifdef ETHERM_COVER\n" + NUEVO + "#else\n" + viejo + "#endif\n" + texto[fin:]

    def un_hilo(t: re.Match) -> str:
        v = t.group(1)
        return (
            "#ifdef ETHERM_COVER\n"
            f"[numthreads(1, 1, 1)] void update(uint {v} : SV_GroupIndex) {{\n"
            "#else\n"
            f"[numthreads(256, 1, 1)] void update(uint {v} : SV_GroupIndex) {{\n"
            "#endif\n" + t.group(2)
        )

    texto, n = HILOS.subn(un_hilo, texto)
    if n:
        hecho.append("update: 1 thread")
    return texto, hecho


def main(args: list[str]) -> int:
    if len(args) < 2:
        print(__doc__)
        return 2
    src, out = Path(args[0]), Path(args[1])
    nombres = None
    if len(args) > 3 and args[2] == "--names":
        nombres = [n.strip() for n in args[3].split(",") if n.strip()]
    if src.resolve() == out.resolve() or out.resolve().is_relative_to(src.resolve()):
        print("La carpeta de salida tiene que ser otra (fuera de la de entrada).")
        return 2
    carpetas = sorted(p for p in src.iterdir() if p.is_dir() and (nombres is None or p.name in nombres))
    mal = 0
    for d in carpetas:
        dst = out / d.name
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(d, dst)
        hecho = []
        for f in sorted(dst.glob("*.hlsl")):
            crudo = f.read_bytes()
            texto = crudo.decode("utf-8-sig")
            try:
                nuevo, que = migrar(texto.replace("\r\n", "\n"))
            except ValueError as e:
                print(f"{d.name}/{f.name}: not migrated: {e}")
                mal += 1
                continue
            if que:
                if b"\r\n" in crudo:
                    nuevo = nuevo.replace("\n", "\r\n")
                f.write_bytes(nuevo.encode("utf-8-sig" if crudo.startswith(b"\xef\xbb\xbf") else "utf-8"))
                hecho.append(f"{f.name} ({', '.join(que)})")
        print(f"{d.name}: {'; '.join(hecho) if hecho else 'nothing to migrate'}")
    return 1 if mal else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
