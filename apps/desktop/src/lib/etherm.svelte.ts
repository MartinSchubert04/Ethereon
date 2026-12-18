// Los paneles de Etherm de esta ventana (ver components/EthermPane.svelte y
// src-tauri/src/etherm.rs). Cada panel es una ventana nativa de Etherm encima del WebView: aca
// se le dice donde va (el lugar de su caja en pixeles fisicos), si se ve, y que huecos dejar
// donde lo pisa algo flotante de la interfaz (lib/overlay.ts). Se mide y se manda solo lo que
// cambio, en rafagas de cuadros cuando algo se mueve (animaciones, arrastres, cambiar de
// pestaña) y cada medio segundo por las dudas.
//
// Tambien: reparte los avisos de Etherm a cada panel, corre los atajos que Etherm devuelve,
// le pasa la lista de esos atajos (de Settings) y le avisa cuando el foco vuelve a la interfaz.
import { listen } from "@tauri-apps/api/event";
import { api, errText, type EthermEvent, type EthermRect } from "./api";
import { onOverlays, overlayRect, overlays } from "./overlay";
import { prefs } from "./prefs.svelte";
import { movingPane, runChord } from "./shortcuts";
import { app, hasEtherm, toast, type TermTab } from "./state.svelte";

interface Pane {
  id: number;
  el: HTMLElement | null;
  /** Si su pestaña (o su lugar en el grupo) se ve. */
  shown: () => boolean;
  on: (e: EthermEvent) => void;
  owner: symbol | null;
  /** Lo ultimo que se mando (para no repetir). */
  sent: { rect: string; visible: boolean; holes: string };
  /** Mediciones seguidas en que se veria pero sigue oculto (ver `SHOW_AFTER`). */
  pending: number;
  closeTimer?: ReturnType<typeof setTimeout>;
}

const panes = new Map<number, Pane>();

/** El rectangulo de `el` en pixeles fisicos de la ventana. */
export function rectOf(el: HTMLElement): EthermRect {
  const r = el.getBoundingClientRect();
  const d = devicePixelRatio || 1;
  const x = Math.round(r.left * d);
  const y = Math.round(r.top * d);
  return [x, y, Math.max(0, Math.round(r.right * d) - x), Math.max(0, Math.round(r.bottom * d) - y)];
}

/** Si el panel se veria: su pestaña esta a la vista, nada lo oculta (vault bloqueado, otra
 *  vista) y tiene tamaño. */
export function visibleOf(el: HTMLElement | null, shown: boolean): boolean {
  if (!el || !shown || !el.isConnected) return false;
  if (!el.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return false;
  const r = el.getBoundingClientRect();
  return r.width > 1 && r.height > 1;
}

/** Los huecos de un panel: lo flotante que lo pisa, recortado a el, en pixeles fisicos. */
function holesOf(el: HTMLElement): EthermRect[] {
  const p = el.getBoundingClientRect();
  const d = devicePixelRatio || 1;
  const out: EthermRect[] = [];
  for (const o of overlays()) {
    if (el.contains(o)) continue;
    const r = overlayRect(o);
    if (!r) continue;
    const left = Math.max(r.left, p.left);
    const top = Math.max(r.top, p.top);
    const right = Math.min(r.right, p.right);
    const bottom = Math.min(r.bottom, p.bottom);
    if (right <= left || bottom <= top) continue;
    const x = Math.floor(left * d);
    const y = Math.floor(top * d);
    out.push([x, y, Math.ceil(right * d) - x, Math.ceil(bottom * d) - y]);
  }
  return out;
}

/** Un panel que pasa a verse (recien abierto, otra pestaña) se muestra despues de esta cantidad
 *  de mediciones (cuadros) seguidas: asi el WebView ya pinto la vista nueva y la ventana de Etherm
 *  no aparece un instante encima de lo que se estaba yendo (la barra de Hosts, la otra pestaña).
 *  Etherm dibuja su primer cuadro aunque este oculto: mostrarlo es inmediato. */
const SHOW_AFTER = 2;

/** Mide cada panel y manda lo que cambio. Devuelve si mando algo. */
function sync(): boolean {
  let any = false;
  for (const p of panes.values()) {
    if (!p.owner || !p.el) continue;
    const visible = visibleOf(p.el, p.shown());
    if (visible) {
      const rect = rectOf(p.el);
      const rk = rect.join(",");
      if (rk !== p.sent.rect) {
        p.sent.rect = rk;
        api.ethermPaneBounds(p.id, rect).catch(() => {});
        any = true;
      }
      const holes = holesOf(p.el);
      const hk = JSON.stringify(holes);
      if (hk !== p.sent.holes) {
        p.sent.holes = hk;
        api.ethermPaneHoles(p.id, holes).catch(() => {});
        any = true;
      }
    }
    if (visible && !p.sent.visible && ++p.pending < SHOW_AFTER) {
      any = true; // sigue midiendo en el proximo cuadro
      continue;
    }
    p.pending = 0;
    if (visible !== p.sent.visible) {
      p.sent.visible = visible;
      api.ethermPaneVisible(p.id, visible).catch(() => {});
      any = true;
    }
  }
  return any;
}

let raf = 0;
let idle = 0;
/** Algo se movio: se mide en cada cuadro hasta que pasen 20 seguidos sin cambios. */
export function kick() {
  idle = 0;
  if (!raf && panes.size) raf = requestAnimationFrame(frame);
}
function frame() {
  raf = 0;
  idle = sync() ? 0 : idle + 1;
  if (idle < 20 && panes.size) raf = requestAnimationFrame(frame);
}

// ---- paneles

/** Un panel de esta ventana pasa a dibujarse en `el` (recien abierto, o tomado de otro panel
 *  de la pestaña o de otra pestaña). Devuelve la marca con la que se lo suelta. */
export function claim(
  id: number,
  el: HTMLElement,
  shown: () => boolean,
  on: (e: EthermEvent) => void,
  sent?: { rect: EthermRect; visible: boolean },
): symbol {
  init();
  const owner = Symbol(String(id));
  const p = panes.get(id);
  if (p) {
    clearTimeout(p.closeTimer);
    Object.assign(p, { el, shown, on, owner });
    // El lugar es otro: se vuelve a mandar todo.
    p.sent.rect = "";
    p.sent.holes = "";
  } else {
    panes.set(id, {
      id,
      el,
      shown,
      on,
      owner,
      sent: { rect: sent ? sent.rect.join(",") : "", visible: sent?.visible ?? false, holes: "[]" },
      pending: 0,
    });
  }
  kick();
  return owner;
}

/** Si el panel `id` esta en esta ventana (para tomarlo sin pedirselo a Etherm). */
export const hereAlready = (id: number) => panes.has(id);

/** El componente del panel se desmonta. Si su pestaña se esta mudando (`keep`), el panel
 *  espera a que otro lo tome; si nadie lo toma en unos segundos, se cierra. Si no, se cierra. */
export function release(id: number, owner: symbol, keep: boolean) {
  const p = panes.get(id);
  if (!p || p.owner !== owner) return; // ya lo tomo otro
  p.owner = null;
  p.el = null;
  if (!keep) return close(id);
  if (p.sent.visible) {
    p.sent.visible = false;
    api.ethermPaneVisible(id, false).catch(() => {});
  }
  // Si se fue a otra ventana, Etherm ya lo mudo y este cierre no hace nada (no es de aca).
  p.closeTimer = setTimeout(() => !panes.get(id)?.owner && close(id), 5000);
}

/** Cierra el panel (la shell termina). */
export function close(id: number) {
  const p = panes.get(id);
  if (p) clearTimeout(p.closeTimer);
  panes.delete(id);
  api.ethermPaneClose(id).catch(() => {});
}

/** El panel se perdio (Etherm se cerro): se olvida sin pedirle nada. */
export function forget(id: number) {
  panes.delete(id);
}

// ---- foco

/** Si la ventana esta activa: solo ahi se le da el foco a un panel (nunca se lo saca a otra app). */
export async function windowActive(): Promise<boolean> {
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  return getCurrentWindow().isFocused().catch(() => false);
}

/** El panel con el foco de la pestaña que se ve (en un mosaico, el marcado; en un grupo, el
 *  elegido). */
function activeLeaf(): TermTab | undefined {
  if (app.view !== "terminal") return undefined;
  const t = app.terms.find((x) => x.key === app.activeTerm);
  if (!t?.members) return t;
  return t.members.find((m) => m.key === (t.layout ? t.focus : t.activeMember));
}

/** Etherm devolvio un atajo de Ethereon: corre, y el foco va a donde corresponde despues. */
function onKey(id: number, chord: string) {
  const el = panes.get(id)?.el;
  if (!el) return;
  runChord(el, chord);
  setTimeout(() => {
    const a = document.activeElement;
    const typing = !!a && a !== document.body && !!(a as HTMLElement).closest?.("input, textarea, [contenteditable], .xterm");
    const leaf = activeLeaf();
    // Mover un panel con el teclado: la interfaz tiene que ver cuando se sueltan las teclas.
    // Un campo (New tab), un menu o dialogo, o una terminal de Ethereon: el teclado tiene que
    // llegar al WebView.
    const floating = [...overlays()].some((o) => overlayRect(o));
    if (movingPane() || typing || floating || app.quickOpen || !leaf || leaf.engine !== "etherm") {
      api.ethermWebviewFocus().catch(() => {});
    } else app.focusTick++;
  }, 0);
}

/** Lo que haria un click afuera de New tab, los menus y las listas abiertas. */
function clickedOutside() {
  app.quickOpen = false;
  const at = { bubbles: true, cancelable: true, clientX: -1, clientY: -1 };
  document.body.dispatchEvent(new PointerEvent("pointerdown", at));
  document.body.dispatchEvent(new MouseEvent("mousedown", at));
}

// ---- avisos de Etherm, teclas y foco de la interfaz

let started = false;
let lastKeys = "";
function init() {
  if (started) return;
  started = true;
  // Si esta pagina se recargo, los paneles de antes quedaron sin dueño encima: se cierran.
  api.ethermWindowReset().catch(() => {});
  listen<EthermEvent>("etherm-embed", (e) => {
    const ev = e.payload;
    if (ev.ev === "gone") {
      for (const p of [...panes.values()]) if (ev.ids?.length ? ev.ids.includes(p.id) : p.id <= ev.last) p.on(ev);
      return;
    }
    if (ev.ev === "hello") return;
    if (ev.ev === "error" && ev.id == null) return toast(`Etherm: ${ev.message}`, true);
    const p = panes.get(ev.id!);
    if (!p) return;
    if (ev.ev === "key") return onKey(ev.id, ev.chord);
    // Un click en la terminal es un click afuera de lo que este abierto en la interfaz, pero el
    // WebView no lo ve (lo recibe la ventana de Etherm): New tab se cierra, y los menus que se
    // cierran con un click afuera reciben uno.
    if (ev.ev === "focus") clickedOutside();
    // "ready" tambien llega despues de mudarlo de ventana (`reparent`), que le borra los
    // huecos (y puede darle otra ventana nativa): se vuelven a mandar.
    if (ev.ev === "ready") {
      p.sent.holes = "";
      kick();
    }
    p.on(ev);
  });
  // El WebView recupero el foco (se hizo clic en la interfaz): Etherm deja de mostrar el
  // cursor con foco.
  window.addEventListener("focus", () => panes.size && api.ethermPaneBlur().catch(() => {}));
  window.addEventListener("resize", kick);
  for (const ev of ["transitionrun", "transitionend", "animationstart", "animationend", "scroll"]) document.addEventListener(ev, kick, true);
  // Lo que sigue al mouse (el rotulo de arrastrar) se mueve sin cambiar de tamaño.
  window.addEventListener("pointermove", () => overlaysOpen() && kick(), true);
  onOverlays(kick);
  setInterval(() => panes.size && sync(), 500);
  $effect.root(() => {
    // Cambiar de pestaña, de vista, de mosaico: los paneles cambian de lugar o se ocultan.
    $effect(() => {
      void app.view;
      void app.activeTerm;
      void app.status?.unlocked;
      void app.sidebarOverlay;
      for (const t of app.terms) void [t.layout, t.focus, t.activeMember, t.members?.length];
      kick();
    });
    // Los atajos que Etherm devuelve en vez de usarlos.
    $effect(() => {
      const c = forwardedChords();
      const k = c.join(" ");
      if (k === lastKeys) return;
      lastKeys = k;
      hasEtherm().then((ok) => {
        if (ok) api.ethermKeys(c).catch(() => {});
      });
    });
  });
}

function overlaysOpen() {
  for (const _ of overlays()) return true;
  return false;
}

/** Las combinaciones de Ethereon que funcionan tambien dentro de un panel de Etherm, en el
 *  formato de Settings ("Ctrl+Shift+T", "Ctrl+Shift+Arrows"), que es el del protocolo. El resto
 *  (copiar, pegar, buscar, Ctrl R) son de Etherm; Ctrl , Ctrl C, Ctrl V, Ctrl F y Ctrl Shift P
 *  nunca se piden (etherm.rs las saca). Pasar a la terminal siguiente y moverla solo si la
 *  pestaña tiene varias: si no, Shift Tab y Ctrl Shift flechas son de la shell. */
export function forwardedChords(): string[] {
  const b = prefs.binds;
  const out = [b.newTab, b.newLocal, b.openEtherm, b.closeTabAnywhere, b.nextTab, b.prevTab, b.lock];
  if (!prefs.term.ctrlWToShell) out.push(b.closeTab);
  for (let i = 1; i <= 9; i++) out.push(`Ctrl+${i}`);
  const t = app.terms.find((x) => x.key === app.activeTerm);
  if ((t?.members?.length ?? 0) > 1) {
    out.push(b.nextPane);
    if (t?.layout) out.push(b.movePane);
  }
  return [...new Set(out.filter(Boolean))];
}

/** Arranca Etherm antes del primer panel (si las pestañas locales son de Etherm). */
export function prestart() {
  init();
  api.ethermHostStart().catch((e) => console.warn("etherm", errText(e)));
}

export { init as initEtherm };
