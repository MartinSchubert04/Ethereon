// Terminales vivas de esta ventana. Cada una (xterm + canal + sesion) vive aparte del panel
// que la muestra: al mover una terminal a otra pestaña o panel de la misma ventana, el panel
// viejo la estaciona y el nuevo la adopta, moviendo el mismo elemento. No se reconecta ni se
// repite nada: sigue igual, con todo su historial.
//
// Entre ventanas no se puede (cada ventana es otro WebView): ahi se usa term_detach/attach.
import type { FitAddon } from "@xterm/addon-fit";
import type { Terminal } from "@xterm/xterm";
import { api, type TermEvent } from "./api";
import type { TermTab } from "./state.svelte";

export interface Live {
  term: Terminal;
  fit: FitAddon;
  /** Sesion del backend; 0 sin conexion. */
  id: number;
  /** Repitiendo lo ultimo que se vio al retomar desde otra ventana. */
  replaying: boolean;
  /** Lo que hace con cada mensaje el panel que la muestra ahora. */
  handle: (m: TermEvent) => void;
  /** El registro (pestaña o panel) que la representa ahora. */
  me: () => TermTab;
  /** Teclas y seleccion: los maneja el panel actual (portapapeles, atajos). */
  keys: (e: KeyboardEvent) => boolean;
  selection: () => void;
  parked: boolean;
  /** Se cerro (la pestaña, no la sesion): una conexion que llegue despues ya no es de nadie. */
  closed?: boolean;
  /** El resaltado de sintaxis de esta terminal (ver lib/highlight.ts). */
  hl?: import("./highlight").Highlighter;
  /** Las sugerencias en gris de esta terminal (ver lib/suggest.ts). */
  sug?: import("./suggest").Suggester;
}

/** Por clave del panel que la muestra. */
const byKey = new Map<number, Live>();

export function own(key: number, l: Live) {
  byKey.set(key, l);
}

export function drop(key: number, l: Live) {
  if (byKey.get(key) === l) byKey.delete(key);
}

/** Estacionadas, por la clave del panel que las solto. Aparte de `byKey`: un panel nuevo con
 *  esa misma clave (la pestaña que vuelve a ser comun, ver `untile`) puede adoptar otra
 *  terminal sin pisar la que espera ser adoptada en otro lado. */
const parkedByKey = new Map<number, Live>();

/** Los paneles de Etherm que otro componente va a tomar en este mismo cambio: el que se desmonta no los
 *  cierra. No alcanza con `moving`: al desmontarse, Svelte da los valores de antes del cambio, y la
 *  shell del panel que quedaba solo en un mosaico se cerraba. */
export const staying = new Set<number>();

/** El panel `key` se va a desmontar y otro va a tomar su terminal. Si nadie la toma en unos
 *  segundos (algo fallo), se cierra para no dejar sesiones colgadas. */
export function park(key: number): boolean {
  const l = byKey.get(key) ?? parkedByKey.get(key);
  if (!l) return false;
  byKey.delete(key);
  parkedByKey.set(key, l);
  l.parked = true;
  setTimeout(() => {
    if (!l.parked || parkedByKey.get(key) !== l) return;
    parkedByKey.delete(key);
    l.closed = true;
    if (l.id) api.termClose(l.id).catch(() => {});
    l.term.dispose();
  }, 5000);
  return true;
}

/** Filas y columnas de la terminal del panel `key` (para repetir su historial con el mismo
 *  tamaño en otra ventana). */
/** El texto de las ultimas `lines` lineas de la terminal `key` (sin colores), para volver a
 *  mostrarlo despues de actualizar. Sin las lineas vacias del final. */
export function textOf(key: number, lines = 400): string | undefined {
  const t = byKey.get(key)?.term;
  if (!t) return undefined;
  const b = t.buffer.active;
  const out: string[] = [];
  for (let i = Math.max(0, b.length - lines); i < b.length; i++) {
    const line = b.getLine(i);
    if (!line) continue;
    // Una linea larga que siguio en la de abajo se une, para no partirla en otro ancho.
    if (line.isWrapped && out.length) out[out.length - 1] += line.translateToString(true);
    else out.push(line.translateToString(true));
  }
  while (out.length && !out[out.length - 1].trim()) out.pop();
  return out.length ? out.join("\n") : undefined;
}

export function sizeOf(key: number): { cols: number; rows: number } | undefined {
  const t = byKey.get(key)?.term;
  return t ? { cols: t.cols, rows: t.rows } : undefined;
}

/** Toma la terminal que estaciono el panel `from`. */
export function adopt(from: number, key: number): Live | null {
  const l = parkedByKey.get(from);
  if (!l?.parked) return null;
  l.parked = false;
  parkedByKey.delete(from);
  byKey.set(key, l);
  return l;
}
