// Al volver de una actualizacion, que pestaña o panel de la sesion guardada toma cada panel de
// Etherm que siguio andando.

interface Saved {
  eid?: number;
  members?: Saved[];
}

/** Deja en cada pestaña solo un `eid` que se pueda tomar, y devuelve los que tienen dueño. Los de
 *  `alive` que no estan ahi van en pestañas nuevas. */
export function claimPanes(tabs: Saved[], alive: Set<number>): Set<number> {
  const used = new Set<number>();
  const keep = (m: Saved) => {
    // En un mosaico las shells son de sus paneles. La pestaña conserva el `eid` de cuando era una
    // sola: si lo tomaba ella, el primer panel abria una shell nueva y la suya quedaba sin mostrar.
    // Un panel que ya no esta (o que otra pestaña ya tomo) tampoco se toma: se abre uno nuevo.
    if (m.members || (m.eid != null && (!alive.has(m.eid) || used.has(m.eid)))) m.eid = undefined;
    if (m.eid != null) used.add(m.eid);
    m.members?.forEach(keep);
  };
  tabs.forEach(keep);
  return used;
}
