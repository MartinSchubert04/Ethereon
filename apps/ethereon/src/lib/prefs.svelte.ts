// Preferencias de la interfaz: atajos y terminal. No afectan la seguridad, asi que viven
// en el almacenamiento del WebView (las de seguridad estan en el vault).

export type Action =
  | "newTab"
  | "newLocal"
  | "openEtherm"
  | "refresh"
  | "save"
  | "newItem"
  | "zoomIn"
  | "zoomOut"
  | "zoomReset"
  | "closeTab"
  | "closeTabAnywhere"
  | "nextTab"
  | "prevTab"
  | "nextPane"
  | "movePane"
  | "sidebar"
  | "search"
  | "settings"
  | "lock"
  | "termCopy"
  | "termPaste"
  | "termBreak"
  | "acceptSuggestion";

export const ACTIONS: { id: Action; label: string; def: string }[] = [
  { id: "newTab", label: "New tab (pick a host or local shell)", def: "Ctrl+T" },
  { id: "newLocal", label: "New local terminal (the default one, see Terminal)", def: "Ctrl+Shift+T" },
  { id: "openEtherm", label: "New Etherm tab, the native terminal (in the folder of the local tab you're on)", def: "Ctrl+Shift+E" },
  { id: "refresh", label: "Refresh: folders in SFTP, reconnect a tab that lost its connection", def: "Ctrl+R" },
  { id: "closeTab", label: "Close tab", def: "Ctrl+W" },
  { id: "closeTabAnywhere", label: "Close tab, also from inside a terminal", def: "Ctrl+Shift+W" },
  { id: "nextTab", label: "Next tab", def: "Ctrl+Tab" },
  { id: "prevTab", label: "Previous tab", def: "Ctrl+Shift+Tab" },
  { id: "nextPane", label: "Next terminal in the same tab (only when the tab has several)", def: "Shift+Tab" },
  // Solo cuentan los modificadores: se mantienen apretados y las flechas eligen a donde va.
  {
    id: "movePane",
    label: "Move the terminal in a mosaic: hold it, the arrows show where it goes, it moves when you let go",
    def: "Ctrl+Shift+Arrows",
  },
  { id: "sidebar", label: "Show or hide the sidebar", def: "Ctrl+B" },
  { id: "search", label: "Search hosts", def: "Ctrl+F" },
  { id: "settings", label: "Settings", def: "Ctrl+," },
  { id: "lock", label: "Lock the vault", def: "Ctrl+Shift+L" },
  { id: "save", label: "Save the open form (host, group, credential)", def: "Ctrl+S" },
  { id: "newItem", label: "New host (in Keychain: new credential)", def: "Ctrl+N" },
  { id: "zoomIn", label: "Terminal: bigger text", def: "Ctrl+=" },
  { id: "zoomOut", label: "Terminal: smaller text", def: "Ctrl+-" },
  { id: "zoomReset", label: "Terminal: text size of the theme", def: "Ctrl+0" },
  { id: "termCopy", label: "Terminal: copy selection", def: "Ctrl+Shift+C" },
  { id: "termPaste", label: "Terminal: paste", def: "Ctrl+Shift+V" },
  // Como la tecla Break de PuTTY. Tambien en el clic derecho de la pestaña.
  { id: "termBreak", label: "Serial console: send Break (stops the boot on many devices)", def: "Ctrl+Shift+B" },
  { id: "acceptSuggestion", label: "Terminal: accept the gray suggestion", def: "Tab" },
];

const defaults = () => ({
  binds: Object.fromEntries(ACTIONS.map((a) => [a.id, a.def])) as Record<Action, string>,
  term: {
    /** Copiar apenas se selecciona (como PuTTY). */
    copyOnSelect: false,
    /** Clic derecho: copia si hay seleccion, si no pega (como Windows Terminal). */
    rightClick: true,
    /** Ctrl C copia si hay texto seleccionado; si no, corta el proceso como siempre. */
    ctrlCCopy: true,
    /** Ctrl V pega. Apagado, la shell recibe Ctrl V. */
    ctrlVPaste: true,
    /** Los programas de la terminal pueden copiar al portapapeles (OSC 52): asi copia
     *  Claude Code, tmux o vim dentro de un servidor. Leerlo nunca. */
    osc52Copy: true,
    /** Ctrl W dentro de una terminal va a la shell (borra la palabra anterior). */
    ctrlWToShell: true,
    /** Shift Enter manda Esc Enter: Claude Code (y otros) lo toman como salto de linea sin
     *  mandar el mensaje. Apagado, Shift Enter es un Enter comun. */
    shiftEnterNewline: true,
    /** 0 = lo que diga el tema. */
    fontSize: 0,
    /** Vacio = la del tema. Si no, una o varias familias separadas por coma. */
    fontFamily: "",
    /** Imagenes Sixel con la escala de Windows Terminal (10x20 pixeles por celda). */
    sixelLikeWt: true,
    /** Segundos en la misma carpeta antes de que la pestaña de una shell local tome su nombre.
     *  0 = enseguida, -1 = nunca (se queda con la carpeta donde arranco). */
    folderTitleDelay: 15,
    /** Cuanto tarda la animacion de las letras al cambiar el nombre (ms). 0 = sin animacion. */
    scrambleMs: 700,
    /** Icono de cada shell local en las pestañas (id de shell -> id de lib/icons.ts). */
    shellIcons: {} as Record<string, string>,
    /** Resaltado de sintaxis (IPs, interfaces, up/down, errores...) en todas las terminales.
     *  Apagado de entrada: se prende aca o en cada pestaña con el clic derecho. Ver
     *  lib/highlight.ts. */
    syntax: false,
    /** Sugerencias en gris mientras se escribe en una shell local (como Warp o fish): del
     *  historial y, para rutas, de las carpetas. Se aceptan con el atajo "acceptSuggestion". */
    suggest: true,
    /** Al abrirse la ventana principal sin pestañas (con el vault abierto), abre una con la
     *  terminal predeterminada (sin elegir, la primera shell local: PowerShell 7 si esta). La ventana se crea al abrirla desde la
     *  bandeja y se destruye al cerrarla, asi que pasa cada vez que se abre. */
    shellOnStart: false,
    /** Quien dibuja las pestañas de shells locales: la terminal de Ethereon (xterm) o Etherm
     *  (la nativa, como panel adentro de la pestaña). Vacio = Etherm si esta instalada. */
    localEngine: "" as "" | "ethereon" | "etherm",
    /** La terminal predeterminada: "etherm" o la id de una shell. Vacio = sin elegir. Ver
     *  lib/defaultterm.ts. */
    defaultTerm: "",
  },
  files: {
    /** Donde arranca el panel de esta PC en SFTP: el Escritorio, la carpeta del usuario u otra. */
    localStart: "desktop" as "desktop" | "home" | "custom",
    customPath: "",
  },
  /** Mientras se graba un atajo nuevo, los atajos no corren. */
  recording: false,
});

const KEY = "ethereon.prefs";

function load() {
  const d = defaults();
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    return { ...d, binds: { ...d.binds, ...saved.binds }, term: { ...d.term, ...saved.term }, files: { ...d.files, ...saved.files }, recording: false };
  } catch {
    return d;
  }
}

export const prefs = $state(load());

$effect.root(() => {
  $effect(() => {
    const out = JSON.stringify({ binds: prefs.binds, term: prefs.term, files: prefs.files });
    try {
      localStorage.setItem(KEY, out);
    } catch {}
  });
});

/** Para "Export settings": lo mismo que se guarda en el WebView. */
export function prefsExport() {
  return $state.snapshot({ binds: prefs.binds, term: prefs.term, files: prefs.files });
}

/** "Import settings": encima de los valores de siempre. Del archivo se toman solo las claves
 *  que existen y con el mismo tipo; lo que no trae queda por defecto. */
export function prefsImport(v: unknown) {
  if (!v || typeof v !== "object") return;
  const o = v as Record<string, unknown>;
  const pick = <T extends object>(def: T, src: unknown): T => {
    const out = { ...def } as Record<string, unknown>;
    if (src && typeof src === "object" && !Array.isArray(src)) {
      for (const [k, x] of Object.entries(src)) if (k in out && typeof x === typeof out[k] && x !== null) out[k] = x;
    }
    return out as T;
  };
  const d = defaults();
  prefs.binds = pick(d.binds, o.binds);
  prefs.term = pick(d.term, o.term);
  prefs.files = pick(d.files, o.files);
}

export function resetBinds() {
  prefs.binds = defaults().binds;
}

/** Cambia un atajo. Si otra accion lo usaba, se lo saca. */
export function setBind(a: Action, combo: string) {
  for (const x of ACTIONS) if (x.id !== a && prefs.binds[x.id] === combo) prefs.binds[x.id] = "";
  prefs.binds[a] = combo;
}

const CODE_KEYS: Record<string, string> = {
  Comma: ",",
  Period: ".",
  Slash: "/",
  Semicolon: ";",
  Quote: "'",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Minus: "-",
  Equal: "=",
  Backquote: "`",
  Space: "Space",
  // Con Ctrl, Windows avisa la tecla Pausa como "Cancel": por el codigo queda "Pause".
  Pause: "Pause",
};

/** "Ctrl+Shift+T" a partir de un evento. Vacio si solo se aprieta un modificador. */
export function comboOf(e: KeyboardEvent): string {
  if (["Control", "Shift", "Alt", "Meta"].includes(e.key)) return "";
  let key: string;
  if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else if (/^Digit[0-9]$/.test(e.code)) key = e.code.slice(5);
  else key = CODE_KEYS[e.code] ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key);
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean);
  return [...mods, key].join("+");
}

export function matches(e: KeyboardEvent, a: Action): boolean {
  const b = prefs.binds[a];
  return !!b && comboOf(e) === b;
}

const ARROWS: Record<string, string> = { ArrowRight: "→", ArrowLeft: "←", ArrowUp: "↑", ArrowDown: "↓" };

/** Para mostrar: "Ctrl Shift T", "Shift →". */
export function pretty(combo: string): string {
  return combo ? combo.split("+").map((k) => ARROWS[k] ?? k).join(" ") : "Not set";
}
