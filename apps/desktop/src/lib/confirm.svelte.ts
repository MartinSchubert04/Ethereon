// Confirmaciones con el modal de la app (en vez del confirm() nativo de Windows).
import { Turns } from "./turns";

export interface Ask {
  title: string;
  body?: string;
  confirm?: string;
  danger?: boolean;
}

export interface Prompt extends Ask {
  placeholder?: string;
  secret?: boolean;
}

export const confirmState = $state({
  open: false,
  title: "",
  body: "",
  confirm: "OK",
  danger: false,
  /** Con input, el modal pide un texto (por ejemplo una contraseña). */
  input: null as null | { placeholder: string; secret: boolean },
  value: "",
  resolve: null as ((ok: boolean) => void) | null,
});

interface Asked {
  o: Prompt;
  input: { placeholder: string; secret: boolean } | null;
  /** El texto (vacio sin input), o null si se cancelo. */
  answer: (text: string | null) => void;
}

const turns = new Turns<Asked>(({ o, input, answer }) => {
  Object.assign(confirmState, {
    title: o.title,
    body: o.body ?? "",
    confirm: o.confirm ?? "OK",
    danger: o.danger ?? false,
    input,
    value: "",
    open: true,
    resolve: (ok: boolean) => {
      const text = ok ? confirmState.value : null;
      // Lo escrito puede ser la contraseña maestra: no queda guardado hasta el proximo.
      Object.assign(confirmState, { open: false, value: "", resolve: null });
      answer(text);
      turns.done();
    },
  });
});

export function ask(o: Ask): Promise<boolean> {
  return new Promise((resolve) => turns.add({ o, input: null, answer: (t) => resolve(t !== null) }));
}

/** Como ask, pero pide un texto. Devuelve null si se cancela. */
export function prompt(o: Prompt): Promise<string | null> {
  const input = { placeholder: o.placeholder ?? "", secret: o.secret ?? false };
  return new Promise((resolve) => turns.add({ o, input, answer: resolve }));
}
