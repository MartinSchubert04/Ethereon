// Lo que se escribe en una terminal llega en orden. Cada envio al backend corre por su cuenta y dos
// seguidos se podian cruzar ("sl" en vez de "ls" al escribir rapido o al pegar): por sesion sale uno a
// la vez, y lo que se escribe mientras tanto va todo junto en el siguiente.

type Send = (id: number, data: string) => Promise<void>;

export class Writes {
  private send: Send;
  /** Por sesion: lo que espera, y el envio que se lo va a llevar. */
  private waiting = new Map<number, { text: string; sent: Promise<void> }>();
  private busy = new Map<number, Promise<unknown>>();

  constructor(send: Send) {
    this.send = send;
  }

  write(id: number, data: string): Promise<void> {
    const w = this.waiting.get(id);
    if (w) {
      w.text += data;
      return w.sent;
    }
    const before = this.busy.get(id);
    if (!before) return this.start(id, this.send(id, data));
    const next = { text: data, sent: Promise.resolve() };
    // Si el anterior fallo, este se intenta igual: el error ya lo tuvo quien lo mando.
    next.sent = before.then(
      () => this.take(id),
      () => this.take(id),
    );
    this.waiting.set(id, next);
    return next.sent;
  }

  private take(id: number): Promise<void> {
    const text = this.waiting.get(id)?.text ?? "";
    this.waiting.delete(id);
    return this.start(id, this.send(id, text));
  }

  private start(id: number, p: Promise<void>): Promise<void> {
    this.busy.set(id, p);
    const done = () => {
      if (this.busy.get(id) === p) this.busy.delete(id);
    };
    p.then(done, done);
    return p;
  }
}
