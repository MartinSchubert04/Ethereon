// La terminal predeterminada (Settings → Terminal): la primera fila de New tab y la que abren
// "New local terminal" y el arranque. Se guarda como la fila de New tab que es: "etherm" o la id
// de una shell. Vacio = como siempre: Etherm primera en New tab, y el atajo abre la primera shell
// donde diga "Local terminals open in".

export const ETHERM = "etherm";

/** Las filas de esta PC en New tab, con la predeterminada primera. Si ya no esta (se desinstalo),
 *  quedan en el orden de siempre. */
export function localRows(shells: string[], etherm: boolean, def: string): string[] {
  const rows = [...(etherm ? [ETHERM] : []), ...shells];
  return rows.includes(def) ? [def, ...rows.filter((r) => r !== def)] : rows;
}

/** Que abre el atajo: lo mismo que la primera fila, si se eligio una. Sin `engine`, la dibuja quien
 *  diga "Local terminals open in". `null`: no hay ninguna. */
export function defaultTerm(shells: string[], etherm: boolean, def: string): { shell: string; engine?: "etherm" | "ethereon" } | null {
  if (def === ETHERM && etherm) return { shell: "default", engine: "etherm" };
  if (shells.includes(def)) return { shell: def, engine: "ethereon" };
  return shells.length ? { shell: shells[0] } : null;
}
