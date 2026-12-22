// Los comandos escritos en Ethereon, por shell o host, para las sugerencias en gris (suggest.ts).
// Quedan en el almacenamiento del WebView, que es texto plano: por eso solo se guardan con las
// sugerencias prendidas, y nunca una linea que parece llevar una clave (como hace PSReadLine con su
// historial). Ante la duda no se guarda: lo unico que se pierde es una sugerencia.

const KEY = "ethereon.history";
const MAX = 500;

const SECRET: RegExp[] = [
  // password=, --token x, API_KEY=, SECRET..., Authorization: Bearer
  /pass(word|wd|phrase|code)?\b|passwd|\bpwd=|_pass\b|secret|token|api[-_]?key|access[-_]?key|private[-_]?key|credential|asplaintext|\bbearer\b|\bauthorization\b|\bbasic\s+[a-z0-9+/]{8,}/i,
  // usuario:clave@host
  /:\/\/[^\s/@:]*:[^\s/@]+@/,
  // curl -u usuario:clave, redis-cli -a clave, sshpass -p, mysql -pclave
  /\bcurl\b.*\s(-u|--user|--proxy-user)[\s=]*\S+:\S/,
  /\bredis-cli\b.*\s(-a|--pass)\b/,
  /\bsshpass\b/,
  /\b(mysql|mysqldump|mysqladmin|mariadb|mariadb-dump)\b.*\s-p\S/,
  /\bsqlcmd\b.*\s-P\s*\S/,
  /\bnet\s+user\s+\S+\s+[^\s/]/i,
  // Claves con formato conocido (GitHub, AWS, OpenAI/Anthropic, Slack, JWT)
  /\b(gh[pousr]_|github_pat_|glpat-|AKIA|ASIA|sk-|xox[abprs]-|eyJ[\w-]+\.)/,
];

/** Una cadena larga sin sentido aparente: letras y numeros mezclados, sin separadores. Los commits de
 *  git (40 en hexa) y los ids de Docker no cuentan. */
const random = (w: string) => /^[A-Za-z0-9+/_=-]{28,}$/.test(w) && /[a-z]/.test(w) && /[A-Z]/.test(w) && /\d/.test(w);

/** La linea parece llevar una clave. */
export function looksSecret(cmd: string): boolean {
  return SECRET.some((r) => r.test(cmd)) || cmd.split(/[\s"'=:,]+/).some(random);
}

type Store = Record<string, string[]>;

/** Lee lo guardado sin las lineas con claves (las versiones de antes guardaban todas). */
export function clean(raw: string | null): Store {
  const out: Store = {};
  try {
    const h: unknown = JSON.parse(raw ?? "{}");
    if (h && typeof h === "object")
      for (const [k, v] of Object.entries(h)) if (Array.isArray(v)) out[k] = v.filter((c) => typeof c === "string" && !looksSecret(c)).slice(-MAX);
  } catch {}
  return out;
}

let mine: Store | null = null;

function save() {
  try {
    localStorage.setItem(KEY, JSON.stringify(mine));
  } catch {}
}

/** Saca de lo guardado por versiones de antes lo que parece una clave. Al arrancar. */
export function tidy() {
  const raw = localStorage.getItem(KEY);
  if (raw === null) return;
  mine = clean(raw);
  if (JSON.stringify(mine) !== raw) save();
}

export function commandsOf(profile: string): string[] {
  mine ??= clean(localStorage.getItem(KEY));
  return mine[profile] ?? [];
}

export function remember(profile: string, cmd: string) {
  if (looksSecret(cmd)) return;
  // De lo guardado y no de la copia: otra ventana pudo agregar o borrar.
  mine = clean(localStorage.getItem(KEY));
  mine[profile] = [...(mine[profile] ?? []).filter((c) => c !== cmd), cmd].slice(-MAX);
  save();
}

export function forgetAll() {
  mine = {};
  localStorage.removeItem(KEY);
}
