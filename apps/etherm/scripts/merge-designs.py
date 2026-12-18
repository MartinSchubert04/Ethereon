"""Junta dos diseños de Etherm que son el mismo dibujo hecho de dos maneras (`sailboat` y `sailboat-hd`)
en uno solo con dos modos de render (docs/etherm-designs.md, "Render modes").

    python merge-designs.py <base> <otro> --mode hd --label HD --base-mode dots --base-label Dots

- El diseño que queda es `<base>`: su design.json pasa a ser el de siempre mas `"modes"`, donde el modo
  de `<otro>` guarda solo lo que cambia (un JSON merge patch: overlay, imagenes, colores, capas...).
- Los archivos de `<otro>` se copian a la carpeta de `<base>`; si uno se llama igual que uno de `<base>` y
  no es igual, se copia como `nombre-<modo>.ext` y el JSON lo nombra asi.
- Antes de tocar nada guarda las dos carpetas en `<config>/designs-backup-<fecha>/` (fuera de `designs`,
  asi no aparecen como diseños). Despues borra la carpeta de `<otro>` (salvo `--keep`).
- `etherm.toml`: lo que nombraba a `<otro>` (`design = "sailboat-hd"`, `overlay = ...`) pasa a nombrar a
  `<base>`, con `[cover.render_by_design] <base> = "<modo>"`, asi se sigue viendo igual.
- Los modos genericos de Etherm (ASCII, Dither, Dots) redibujan el de `<otro>` (`"generic"`), que suele
  ser el realista; `--generic base` los pone sobre el de base.
- `--dry-run` dice lo que haria sin escribir nada. Comprueba que aplicar el modo al de base da
  exactamente el JSON de `<otro>` antes de escribir.

Necesita un Etherm que entienda `"modes"` (0.17 o mas nuevo): uno de antes avisa que `modes` es una
clave que no conoce y muestra solo el de base. La carpeta de configuracion es `ETHERM_CONFIG_DIR` o
`~/.config/etherm`; `--config` la cambia.
"""

import argparse
import copy
import datetime
import filecmp
import json
import os
import re
import shutil
import sys


def config_dir(arg):
    if arg:
        return arg
    return os.environ.get("ETHERM_CONFIG_DIR") or os.path.join(os.path.expanduser("~"), ".config", "etherm")


def read_json(path):
    with open(path, encoding="utf-8-sig") as f:
        return json.load(f)


def diff(a, b):
    """El merge patch (RFC 7396) que lleva `a` a `b`."""
    out = {}
    for k, v in b.items():
        if k not in a:
            out[k] = copy.deepcopy(v)
        elif isinstance(v, dict) and isinstance(a[k], dict):
            d = diff(a[k], v)
            if d:
                out[k] = d
        elif a[k] != v:
            out[k] = copy.deepcopy(v)
    for k in a:
        if k not in b:
            out[k] = None
    return out


def merge(into, patch):
    """Lo mismo que hace Etherm (design.rs, `merge`)."""
    for k, v in patch.items():
        if v is None:
            into.pop(k, None)
        elif isinstance(v, dict) and isinstance(into.get(k), dict):
            merge(into[k], v)
        else:
            into[k] = copy.deepcopy(v)


def rename_refs(value, names):
    """Cambia los textos que son exactamente un archivo renombrado (`"knight.png"` -> `"knight-hd.png"`)."""
    if isinstance(value, dict):
        return {k: rename_refs(v, names) for k, v in value.items()}
    if isinstance(value, list):
        return [rename_refs(v, names) for v in value]
    if isinstance(value, str):
        key = value.replace("\\", "/")
        return names.get(key, value)
    return value


def files_of(folder):
    out = []
    for root, _, files in os.walk(folder):
        for f in files:
            out.append(os.path.relpath(os.path.join(root, f), folder).replace("\\", "/"))
    return sorted(out)


def fix_toml(path, base, other, mode, dry):
    """`etherm.toml`: lo que nombraba a `other` nombra a `base` con su modo."""
    if not os.path.isfile(path):
        return []
    with open(path, encoding="utf-8-sig") as f:
        text = f.read()
    said = []
    pat = re.compile(r'^(\s*(?:design|overlay)\s*=\s*)(["\'])' + re.escape(other) + r'\2', re.M)
    if not pat.search(text):
        return said
    text = pat.sub(lambda m: m.group(1) + m.group(2) + base + m.group(2), text)
    said.append(f'{path}: "{other}" -> "{base}" with render "{mode}"')
    line = f'{base} = "{mode}"\n'
    head = re.search(r"^\[cover\.render_by_design\]\s*$", text, re.M)
    if head:
        # Una entrada que ya tenia para `base` se cambia.
        body_start = head.end() + 1
        nxt = re.search(r"^\[", text[body_start:], re.M)
        body_end = body_start + (nxt.start() if nxt else len(text) - body_start)
        body = text[body_start:body_end]
        own = re.compile(r"^\s*" + re.escape(base) + r"\s*=.*\n?", re.M)
        body = own.sub("", body)
        text = text[:body_start] + line + body + text[body_end:]
    else:
        text = text.rstrip("\n") + "\n\n[cover.render_by_design]\n" + line
    if not dry:
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
    return said


def main():
    ap = argparse.ArgumentParser(description="Merge two Etherm designs into one with render modes.")
    ap.add_argument("base", help="the design that stays (a name in designs/)")
    ap.add_argument("other", help="the design that becomes a mode of it")
    ap.add_argument("--mode", required=True, help="the mode name for <other>, like hd")
    ap.add_argument("--label", help="its name in Settings (default: the mode name)")
    ap.add_argument("--base-mode", required=True, help="the mode name for <base> itself, like dots or ascii")
    ap.add_argument("--base-label", help="its name in Settings")
    ap.add_argument("--default", choices=["base", "other"], default="base", help="which one a new tab shows without a choice")
    ap.add_argument("--generic", choices=["base", "other"], default="other", help="which one the generic modes (ASCII, Dither, Dots) redraw")
    ap.add_argument("--config", help="the config folder (default: ETHERM_CONFIG_DIR or ~/.config/etherm)")
    ap.add_argument("--keep", action="store_true", help="do not delete the folder of <other>")
    ap.add_argument("--dry-run", action="store_true", help="say what it would do, write nothing")
    a = ap.parse_args()

    cfg = config_dir(a.config)
    designs = os.path.join(cfg, "designs")
    bdir, odir = os.path.join(designs, a.base), os.path.join(designs, a.other)
    for d in (bdir, odir):
        if not os.path.isfile(os.path.join(d, "design.json")):
            sys.exit(f"no design at {d}")
    A, B = read_json(os.path.join(bdir, "design.json")), read_json(os.path.join(odir, "design.json"))
    if "modes" in A or "modes" in B:
        sys.exit("one of them already has modes: merge by hand")

    # Los archivos de `other` que van a la carpeta de `base`, con otro nombre si chocan.
    names, copies = {}, []
    have = set(files_of(bdir))
    for rel in files_of(odir):
        if rel == "design.json":
            continue
        to = rel
        if rel in have and not filecmp.cmp(os.path.join(bdir, rel), os.path.join(odir, rel), shallow=False):
            stem, ext = os.path.splitext(rel)
            to = f"{stem}-{a.mode}{ext}"
            n = 2
            while to in have:
                to = f"{stem}-{a.mode}{n}{ext}"
                n += 1
            names[rel] = to
        if rel not in have or rel in names:
            copies.append((rel, to))
            have.add(to)
    B2 = rename_refs(B, names)
    patch = diff(A, B2)
    # El nombre del diseño es uno solo; lo demas (about, colores, capas, overlay) va con el modo.
    patch.pop("name", None)

    merged = copy.deepcopy(A)
    merged["modes"] = {
        a.base_mode: {"label": a.base_label or a.base_mode},
        a.mode: dict({"label": a.label or a.mode}, **patch),
    }
    if a.default == "other":
        merged["mode"] = a.mode
    # Los modos genericos (ASCII, Dither, Dots) redibujan uno de los dos: por defecto el de <otro>, que
    # suele ser el realista (`--generic base` para el otro).
    merged["generic"] = a.mode if a.generic == "other" else a.base_mode

    # Lo que va a ver Etherm en cada modo tiene que ser lo de antes.
    check = copy.deepcopy(A)
    merge(check, patch)
    want = copy.deepcopy(B2)
    want["name"] = A.get("name")
    if "name" not in A:
        want.pop("name", None)
    if check != want:
        sys.exit("internal check failed: the mode does not rebuild the other design; nothing written")

    say = [f"{a.base} + {a.other} -> {a.base} with modes {a.base_mode} ({'default' if a.default == 'base' else ''}) and {a.mode}"]
    say += [f"  copy {a.other}/{r} -> {a.base}/{t}" for r, t in copies]
    say += [f"  mode {a.mode} changes: {', '.join(sorted(patch)) or 'nothing'}"]
    if a.dry_run:
        say += fix_toml(os.path.join(cfg, "etherm.toml"), a.base, a.other, a.mode, True)
        print("\n".join(say + ["(dry run: nothing written)"]))
        return

    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    backup = os.path.join(cfg, f"designs-backup-{stamp}")
    os.makedirs(backup, exist_ok=True)
    for d, n in ((bdir, a.base), (odir, a.other)):
        dst = os.path.join(backup, n)
        if not os.path.exists(dst):
            shutil.copytree(d, dst)
    say.append(f"  backup in {backup}")
    for rel, to in copies:
        dst = os.path.join(bdir, to)
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copy2(os.path.join(odir, rel), dst)
    tmp = os.path.join(bdir, "design.json.tmp")
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(merged, f, indent=2, ensure_ascii=False)
        f.write("\n")
    os.replace(tmp, os.path.join(bdir, "design.json"))
    say += fix_toml(os.path.join(cfg, "etherm.toml"), a.base, a.other, a.mode, False)
    if not a.keep:
        shutil.rmtree(odir)
        say.append(f"  removed {odir}")
    print("\n".join(say))


if __name__ == "__main__":
    main()
