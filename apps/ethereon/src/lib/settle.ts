// Que un pedido no se conteste sin leerlo: cuando la lista de aprobaciones se mueve, un clic que iba
// al boton de uno puede caer en el de otro que ocupo su lugar.

/** Cuanto tiene que llevar quieto un pedido en su lugar para que sus botones respondan. */
export const SETTLE = 500;

/** Los que son nuevos o cambiaron de lugar entre una lista y la otra. */
export function moved(before: number[], now: number[]): number[] {
  return now.filter((id, i) => before[i] !== id);
}
