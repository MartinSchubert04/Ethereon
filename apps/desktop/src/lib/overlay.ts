// Lo que flota sobre las terminales: menus, Quick open, dialogos, el Drawer, avisos, listas de
// Select, tooltips, la barra lateral flotante... Etherm dibuja sus paneles en ventanas nativas
// encima del WebView, asi que lo que la interfaz pinte encima de un panel quedaria tapado. Cada
// elemento flotante se anota aca (`use:overlay`, o `addOverlay` si se crea a mano) y
// lib/etherm.svelte.ts le abre al panel un hueco donde lo pisa (sin la sombra).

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

/** Si lo flotante usa el teclado (un menu, un dialogo, una lista, el Drawer). Los avisos, los
 *  tooltips, el rotulo de arrastrar y el panel de debug no: con ellos el teclado sigue en la
 *  terminal. */
export function takesKeys(el: HTMLElement): boolean {
  const sel = "[role=dialog], [role=alertdialog], [role=menu], [role=listbox], .drawer";
  return el.matches(sel) || !!el.querySelector(sel);
}

/** El rectangulo que tapa (en px CSS), sin la sombra: debajo de la sombra no hay terminal que
 *  mostrar (el WebView tiene el fondo vacio del panel), y con ella quedaba una franja negra
 *  alrededor de New tab y los menus. Vacio si no se ve. */
export function overlayRect(el: HTMLElement): { left: number; top: number; right: number; bottom: number } | null {
  if (!el.isConnected || !el.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return null;
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return null;
  return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
}
