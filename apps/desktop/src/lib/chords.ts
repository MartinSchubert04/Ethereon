// Atajos de Ethereon como los nombra el protocolo de Etherm: "ctrl+shift+t", "ctrl+tab",
// "ctrl+shift+left", "ctrl+1", "ctrl+,". Minusculas, modificadores en el orden ctrl, alt, shift,
// win; flechas "left/right/up/down"; el resto por su nombre ("tab", "f5", "pageup", "space") o
// su caracter. Etherm devuelve esas combinaciones (evento "key") y aca se vuelven teclas para
// los atajos de siempre (lib/shortcuts.ts).

const MODS = ["ctrl", "alt", "shift", "win"] as const;

/** Nombre de tecla de Ethereon (comboOf) -> nombre del protocolo. */
const TO_CHORD: Record<string, string> = {
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "up",
  ArrowDown: "down",
};

/** "Ctrl+Shift+T" -> ["ctrl+shift+t"]. "Ctrl+Shift+Arrows" (mover panel) da las cuatro flechas. */
export function chordsOf(combo: string): string[] {
  if (!combo) return [];
  const parts = combo.split("+");
  const key = parts.pop()!;
  const mods = MODS.filter((m) => parts.some((p) => p.toLowerCase() === m));
  const keys = key === "Arrows" ? ["left", "right", "up", "down"] : [TO_CHORD[key] ?? key.toLowerCase()];
  return keys.map((k) => [...mods, k].join("+"));
}

/** Teclas cuyo `code` no sale del nombre (comboOf las lee por `code`). */
const CODES: Record<string, string> = {
  ",": "Comma",
  ".": "Period",
  "/": "Slash",
  ";": "Semicolon",
  "'": "Quote",
  "[": "BracketLeft",
  "]": "BracketRight",
  "\\": "Backslash",
  "-": "Minus",
  "=": "Equal",
  "`": "Backquote",
};
const NAMED: Record<string, string> = {
  left: "ArrowLeft",
  right: "ArrowRight",
  up: "ArrowUp",
  down: "ArrowDown",
  arrowleft: "ArrowLeft",
  arrowright: "ArrowRight",
  arrowup: "ArrowUp",
  arrowdown: "ArrowDown",
  tab: "Tab",
  enter: "Enter",
  escape: "Escape",
  esc: "Escape",
  backspace: "Backspace",
  delete: "Delete",
  insert: "Insert",
  home: "Home",
  end: "End",
  pageup: "PageUp",
  pagedown: "PageDown",
  pause: "Pause",
};

/** La tecla que corresponde a una combinacion de Etherm (para un KeyboardEvent). Acepta los
 *  modificadores en cualquier orden y mayusculas. */
export function keyOfChord(chord: string): KeyboardEventInit | null {
  const parts = chord.toLowerCase().split("+");
  // "ctrl++" no existe (se llama "="), pero por las dudas: el ultimo vacio es el "+".
  let k = parts.pop() ?? "";
  if (k === "" && parts.length && parts[parts.length - 1] === "") {
    parts.pop();
    k = "+";
  }
  const has = (m: string) => parts.includes(m) || (m === "ctrl" && parts.includes("control"));
  const init: KeyboardEventInit = {
    ctrlKey: has("ctrl"),
    altKey: has("alt"),
    shiftKey: has("shift"),
    metaKey: has("win") || has("meta"),
    bubbles: true,
    cancelable: true,
  };
  if (/^[a-z]$/.test(k)) return { ...init, key: k, code: `Key${k.toUpperCase()}` };
  if (/^[0-9]$/.test(k)) return { ...init, key: k, code: `Digit${k}` };
  if (/^f([1-9]|1[0-9]|2[0-4])$/.test(k)) return { ...init, key: k.toUpperCase(), code: k.toUpperCase() };
  if (k === "space") return { ...init, key: " ", code: "Space" };
  if (CODES[k]) return { ...init, key: k, code: CODES[k] };
  if (NAMED[k]) return { ...init, key: NAMED[k], code: NAMED[k] };
  return null;
}
