// Los dialogos se muestran de a uno: si hay uno abierto, el siguiente espera su turno. Entre uno y
// otro pasa un momento, para que un doble clic en el primero no conteste el segundo sin leerlo.

/** Cuanto pasa entre que se cierra uno y aparece el siguiente. */
export const PAUSE = 350;

export class Turns<T> {
  private waiting: T[] = [];
  private busy = false;
  private show: (item: T) => void;
  private skip: (item: T) => boolean;
  private pause: number;

  /** `show` muestra uno; cuando la persona contesta hay que llamar a `done`. `skip`: el que le toca
   *  ya no hace falta (se contesto con otro) y se saltea. */
  constructor(show: (item: T) => void, skip: (item: T) => boolean = () => false, pause = PAUSE) {
    this.show = show;
    this.skip = skip;
    this.pause = pause;
  }

  add(item: T) {
    this.waiting.push(item);
    if (!this.busy) this.next();
  }

  done() {
    setTimeout(() => this.next(), this.pause);
  }

  private next() {
    let item = this.waiting.shift();
    while (item !== undefined && this.skip(item)) item = this.waiting.shift();
    this.busy = item !== undefined;
    if (item !== undefined) this.show(item);
  }
}
