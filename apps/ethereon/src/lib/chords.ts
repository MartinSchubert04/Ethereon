// Atajos de Ethereon para Etherm. El protocolo usa el mismo formato que los atajos de Ethereon
// ("Ctrl+Shift+T", "Ctrl+Tab", "Ctrl+1", "Ctrl+Shift+Arrows"): Etherm devuelve cada combinacion
// tal cual (evento "key"), salvo "…+Arrows", que vuelve con la flecha apretada
// ("Ctrl+Shift+ArrowRight"). Aca se vuelven teclas para los atajos de siempre (lib/shortcuts.ts).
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

/** La tecla que corresponde a una combinacion que devolvio Etherm (para un KeyboardEvent).
 *  Acepta los modificadores en cualquier orden y mayusculas. */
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
