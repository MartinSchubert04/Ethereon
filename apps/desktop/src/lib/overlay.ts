// Lo que flota sobre las terminales: menus, Quick open, dialogos, el Drawer, avisos, listas de
// Select, tooltips, la barra lateral flotante... Etherm dibuja sus paneles en ventanas nativas
// encima del WebView, asi que lo que la interfaz pinte encima de un panel quedaria tapado. Cada
// elemento flotante se anota aca (`use:overlay`, o `addOverlay` si se crea a mano) y
// lib/etherm.svelte.ts le abre al panel un hueco donde lo pisa, sombra incluida.

const els = new Set<HTMLElement>();
const watchers = new Set<() => void>();
const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => changed()) : null;

function changed() {
  for (const f of watchers) f();
}

/** Avisa cuando se agrega, se saca o cambia de tamaño algo flotante. */
export function onOverlays(f: () => void): () => void {
  watchers.add(f);
  return () => watchers.delete(f);
}

export function overlays(): Iterable<HTMLElement> {
  return els;
}

export function addOverlay(el: HTMLElement): () => void {
  els.add(el);
  ro?.observe(el);
  changed();
  return () => {
    if (!els.delete(el)) return;
    ro?.unobserve(el);
    changed();
  };
}

/** `use:overlay` (o `use:overlay={abierto}` en algo que esta siempre montado). */
export function overlay(node: HTMLElement, on: boolean = true) {
  let off = on ? addOverlay(node) : null;
  return {
    update(v: boolean = true) {
      if (v && !off) off = addOverlay(node);
      else if (!v && off) {
        off();
        off = null;
      }
    },
    destroy() {
      off?.();
    },
  };
}

/** Cuanto sale la sombra de cada lado (box-shadow calculado). */
export function shadowExtent(boxShadow: string): { l: number; t: number; r: number; b: number } {
  const out = { l: 0, t: 0, r: 0, b: 0 };
  if (!boxShadow || boxShadow === "none") return out;
  // Separa por comas que no esten dentro de rgba(...).
  const parts: string[] = [];
  let depth = 0;
  let cur = "";
  for (const ch of boxShadow) {
    if (ch === "(") depth++;
    else if (ch === ")") depth--;
    if (ch === "," && depth === 0) {
      parts.push(cur);
      cur = "";
    } else cur += ch;
  }
  parts.push(cur);
  for (const p of parts) {
    if (/\binset\b/.test(p)) continue;
    const n = p.replace(/\w+\([^)]*\)/g, "").match(/-?[\d.]+px|\b0\b/g)?.map((x) => parseFloat(x)) ?? [];
    const [x = 0, y = 0, blur = 0, spread = 0] = n;
    const reach = blur + spread;
    out.l = Math.max(out.l, reach - x);
    out.r = Math.max(out.r, reach + x);
    out.t = Math.max(out.t, reach - y);
    out.b = Math.max(out.b, reach + y);
  }
  return out;
}

/** El rectangulo que tapa (en px CSS), con la sombra. Vacio si no se ve. */
export function overlayRect(el: HTMLElement): { left: number; top: number; right: number; bottom: number } | null {
  if (!el.isConnected || !el.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return null;
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return null;
  const s = shadowExtent(getComputedStyle(el).boxShadow);
  return { left: r.left - s.l, top: r.top - s.t, right: r.right + s.r, bottom: r.bottom + s.b };
}
