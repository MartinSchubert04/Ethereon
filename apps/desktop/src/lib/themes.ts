// Temas, paletas y opacidad. Los colores base estan en src/styles/themes.css y las paletas
// en scripts/palettes.py (que genera palettes.css y palettes.gen.ts).
//
// Opacidad: cada tema recuerda la suya (100 = como siempre). Por debajo, el fondo y las
// superficies se vuelven translucidas y la ventana deja ver el escritorio desenfocado (el
// vidrio lo pone Windows, ver window.rs). Los temas estan definidos en <html>; las
// versiones translucidas de sus colores se escriben como estilo en <body>, que es lo que
// heredan los componentes. Asi ningun tema ni paleta tiene que saber de la opacidad.
import { api } from "./api";
import { PALETTES } from "./palettes.gen";
import { SCHEMES } from "./termschemes";

export const THEMES = [
  { id: "default", name: "Default" },
  { id: "warp", name: "Warp" },
  { id: "poolsuite", name: "Poolsuite FM" },
  { id: "haze", name: "Haze" },
  { id: "athanor", name: "Athanor" },
  { id: "neovim", name: "Neovim" },
] as const;

export type ThemeId = (typeof THEMES)[number]["id"];

export function palettesOf(t: ThemeId) {
  return PALETTES[t] ?? [];
}

/** Limites del deslizador de opacidad (en %). */
export const OPACITY_MIN = 30;
export const OPACITY_MAX = 100;

/** Las superficies que se vuelven translucidas. --bg lo pinta body::before (base.css). */
const SURFACES = ["--bg", "--sidebar", "--panel", "--panel-2", "--term-bg"];

const KEY = "ethereon.theme";
const PKEY = (t: ThemeId) => `ethereon.palette.${t}`;
const OKEY = (t: ThemeId) => `ethereon.opacity.${t}`;
/** Los colores de la terminal (Settings → Terminal → Colors). Vacio = los del tema. Uno solo
 *  para todos los temas, como en Termius. */
const SKEY = "ethereon.termscheme";

function read(k: string): string | null {
  try {
    return localStorage.getItem(k);
  } catch {
    return null;
  }
}
function write(k: string, v: string) {
  try {
    localStorage.setItem(k, v);
  } catch {}
}

export function currentTheme(): ThemeId {
  const t = read(KEY) as ThemeId | null;
  return t && THEMES.some((x) => x.id === t) ? t : "default";
}

/** La paleta elegida para un tema (cada tema recuerda la suya). */
export function currentPalette(t: ThemeId): string {
  const p = read(PKEY(t));
  const list = palettesOf(t);
  return p && list.some((x) => x.id === p) ? p : list[0]?.id ?? "";
}

/** El esquema de colores de la terminal elegido ("" = los del tema). */
export function currentScheme(): string {
  const s = read(SKEY);
  return s && SCHEMES.some((x) => x.id === s) ? s : "";
}

/** Las variables de la terminal que pisa un esquema. */
const TERM_VARS = ["--term-bg", "--term-fg", "--term-cursor", "--term-selection", "--term-selection-fg", "--term-ansi"];

/** Pone los colores del esquema en <html>, encima de los del tema y la paleta (un estilo en
 *  el elemento gana a sus reglas). Asi los ve todo lo que usa --term-*: xterm, el marco de
 *  los paneles en mosaico y la opacidad, que los vuelve translucidos como los del tema. */
function applyScheme(id: string) {
  const st = document.documentElement.style;
  for (const v of TERM_VARS) st.removeProperty(v);
  const s = SCHEMES.find((x) => x.id === id);
  if (!s) return;
  st.setProperty("--term-bg", s.bg);
  st.setProperty("--term-fg", s.fg);
  st.setProperty("--term-cursor", s.cursor);
  st.setProperty("--term-selection", s.selection);
  if (s.selectionFg) st.setProperty("--term-selection-fg", s.selectionFg);
  st.setProperty("--term-ansi", s.ansi.join(" "));
}

/** Los colores de un esquema como estilo de un elemento (las mismas variables --term-* que
 *  pisa `applyScheme`), para la terminal de un host que tiene los suyos: lo que esta adentro
 *  los hereda (xterm los lee con `cssVar(nombre, el)`). El fondo sale translucido con la
 *  opacidad de la ventana, como el del tema. "" si no hay esquema: hereda el general. */
export function schemeStyle(id: string | null | undefined): string {
  const s = id ? SCHEMES.find((x) => x.id === id) : undefined;
  if (!s) return "";
  const a = Number(document.body.style.getPropertyValue("--opacity")) || 1;
  const c = a < 1 ? resolve(s.bg) : null;
  const bg = c ? `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${+(c[3] * a).toFixed(3)})` : s.bg;
  return [
    `--term-bg:${bg}`,
    `--term-fg:${s.fg}`,
    `--term-cursor:${s.cursor}`,
    `--term-selection:${s.selection}`,
    // Sin el suyo, que no herede el del esquema general.
    `--term-selection-fg:${s.selectionFg ?? " "}`,
    `--term-ansi:${s.ansi.join(" ")}`,
  ].join(";");
}

/** La opacidad elegida para un tema, en % (cada tema recuerda la suya). */
export function currentOpacity(t: ThemeId): number {
  const n = Number(read(OKEY(t)));
  return Number.isFinite(n) && n >= OPACITY_MIN && n <= OPACITY_MAX ? Math.round(n) : OPACITY_MAX;
}

export function applyTheme(t: ThemeId, palette = currentPalette(t), opacity = currentOpacity(t), scheme = currentScheme()) {
  const el = document.documentElement;
  el.dataset.theme = t;
  el.dataset.palette = palette;
  applyScheme(scheme);
  write(KEY, t);
  write(PKEY(t), palette);
  write(OKEY(t), String(opacity));
  write(SKEY, scheme);
  applyOpacity(opacity);
  window.dispatchEvent(new CustomEvent("themechange"));
}

/** Para "Export settings": el tema, la paleta y la opacidad de cada tema, y los colores de
 *  la terminal. */
export function themeExport() {
  return {
    theme: currentTheme(),
    palettes: Object.fromEntries(THEMES.map((t) => [t.id, currentPalette(t.id)])),
    opacity: Object.fromEntries(THEMES.map((t) => [t.id, currentOpacity(t.id)])),
    scheme: currentScheme(),
  };
}

/** "Import settings": guarda lo que trae y lo aplica. Lo invalido (un tema o una paleta que
 *  ya no existe) lo descartan `current*` al leerlo, como con lo guardado a mano. */
export function themeImport(v: unknown) {
  if (!v || typeof v !== "object") return;
  const o = v as { theme?: unknown; palettes?: unknown; opacity?: unknown; scheme?: unknown };
  const rec = (x: unknown) => (x && typeof x === "object" ? (x as Record<string, unknown>) : {});
  for (const t of THEMES) {
    const p = rec(o.palettes)[t.id];
    if (typeof p === "string") write(PKEY(t.id), p);
    const n = rec(o.opacity)[t.id];
    if (typeof n === "number") write(OKEY(t.id), String(n));
  }
  if (typeof o.theme === "string") write(KEY, o.theme);
  if (typeof o.scheme === "string") write(SKEY, o.scheme);
  const t = currentTheme();
  applyTheme(t, currentPalette(t), currentOpacity(t), currentScheme());
}

/** Lee una variable del tema actual (para la terminal, que no usa CSS). Desde <body>, que
 *  es donde estan los colores ya translucidos, o desde `el` si puede tener los suyos (la
 *  terminal de un host con su esquema, ver `schemeStyle`). */
export function cssVar(name: string, el: Element = document.body): string {
  return getComputedStyle(el).getPropertyValue(name).trim();
}

let glassOn: boolean | null = null;

function applyOpacity(pct: number) {
  const a = Math.min(OPACITY_MAX, Math.max(OPACITY_MIN, pct)) / 100;
  const body = document.body.style;
  body.setProperty("--opacity", String(a));
  if (a >= 1) {
    for (const v of SURFACES) body.removeProperty(v);
    body.removeProperty("--bg-solid");
    body.removeProperty("--float");
  } else {
    // Los valores del tema, resueltos a rgba y con el alfa multiplicado. Resueltos porque
    // la terminal (xterm) no entiende color-mix().
    const theme = getComputedStyle(document.documentElement);
    body.setProperty("--bg-solid", theme.getPropertyValue("--bg"));
    for (const v of SURFACES) {
      const c = resolve(theme.getPropertyValue(v));
      if (c) body.setProperty(v, `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${+(c[3] * a).toFixed(3)})`);
      else body.removeProperty(v);
    }
    // Lo que flota (menu lateral sobre la terminal, busqueda, menus, dialogos, cajones,
    // tooltips) no sigue la opacidad: queda casi opaco para no mezclar su texto con el de
    // atras. Es --sidebar pintado sobre --bg, como se ve con la ventana al 100 %.
    const f = flatten(theme.getPropertyValue("--sidebar"), theme.getPropertyValue("--bg"));
    if (f) body.setProperty("--float", `rgba(${f[0]}, ${f[1]}, ${f[2]}, ${FLOAT_ALPHA})`);
    else body.removeProperty("--float");
  }
  const bg = resolve(getComputedStyle(document.documentElement).getPropertyValue("--bg"));
  if (bg) api.windowEdge([Math.round(bg[0]), Math.round(bg[1]), Math.round(bg[2])], a).catch(() => {});
  const on = a < 1;
  if (on !== glassOn) {
    glassOn = on;
    api.windowGlass(on).catch(() => {});
  }
}

/** Alfa de lo que flota cuando la ventana es translucida (ver `--float`). */
const FLOAT_ALPHA = 0.97;

/** `top` pintado sobre `under` (que se toma opaco), como [r, g, b]. */
function flatten(top: string, under: string): [number, number, number] | null {
  const t = resolve(top);
  const u = resolve(under);
  if (!t) return null;
  if (!u) return [t[0], t[1], t[2]];
  const k = t[3];
  return [0, 1, 2].map((i) => Math.round(t[i] * k + u[i] * (1 - k))) as [number, number, number];
}

/** Cualquier color CSS a [r, g, b, a], via el motor del navegador. null si no es un color. */
function resolve(value: string): [number, number, number, number] | null {
  const probe = document.createElement("span");
  probe.style.color = value.trim();
  if (!probe.style.color) return null;
  document.body.appendChild(probe);
  const m = getComputedStyle(probe).color.match(/rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[,\s/]+([\d.]+))?/);
  probe.remove();
  return m ? [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]] : null;
}
