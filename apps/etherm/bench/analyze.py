# Medianas y p90 (por rango, sin interpolar) de una serie de startbench (series.ps1):
#   python analyze.py final.jsonl
# (a) primer cuadro: Etherm = su marca first-present; Windows Terminal = cuando aparece la ventana
#     (cota inferior: su primer cuadro es despues).
# (b) cover: Etherm = cover-shown (cuadro presentado con el cover); WT = el cover entero en la
#     consola (cota inferior de cuando se ve). Las series de antes lo llaman splash (splash-shown).
# (c) prompt listo: la `x` que el banco tipea al pegarse a la consola, ya dibujada despues del prompt.
#     Etherm = echo-shown; WT = echo en la consola (cota inferior).
import json
import math
import sys
from collections import defaultdict


def nearest(v, q):
    v = sorted(v)
    return v[max(1, math.ceil(q * len(v))) - 1]


def median(v):
    v = sorted(v)
    n = len(v)
    return v[n // 2] if n % 2 else (v[n // 2 - 1] + v[n // 2]) / 2


rows = defaultdict(list)
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.strip()
    if line.startswith("{"):
        r = json.loads(line)
        rows[r["name"]].append(r)

metrics = [
    ("a first frame", lambda r: r["marks"].get("first-present") if "marks" in r and "first-present" in r["marks"] else r.get("show")),
    ("window shown", lambda r: r.get("show")),
    ("composed", lambda r: r.get("marks", {}).get("first-composed")),
    ("b cover", lambda r: next((x for x in (r["marks"].get("cover-shown"), r["marks"].get("splash-shown"), r["seen"].get("cover"), r["seen"].get("splash")) if x is not None), None)),
    ("prompt", lambda r: r["marks"].get("prompt-shown", r["seen"].get("prompt"))),
    ("c prompt+key", lambda r: r["marks"].get("echo-shown", r["seen"].get("echo"))),
    ("busy %", lambda r: r.get("busy")),
]
print(f"{'variant':<12} {'n':>3} " + " ".join(f"{m:>19}" for m, _ in metrics) + "  notes")
for name, rs in rows.items():
    cells = []
    for _, f in metrics:
        v = [x for x in (f(r) for r in rs) if x is not None]
        cells.append(f"{median(v):8.0f} / {nearest(v, 0.9):6.0f}" if v else f"{'-':>19}")
    notes = defaultdict(int)
    for r in rs:
        for n in r["note"].split():
            notes[n] += 1
        # El repuesto reinicia el archivo de fases al mostrarse: su marca es spare-go.
        if name == "spare" and not {"handed-off", "spare-go"} & set(r.get("marks", {})):
            notes["no-spare"] += 1
    print(f"{name:<12} {len(rs):>3} " + " ".join(f"{c:>19}" for c in cells) + "  " + " ".join(f"{k}={v}" for k, v in notes.items()))
