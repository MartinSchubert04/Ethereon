// Probar un host y, si hace falta, pedir que se confirme la huella (una por salto).
import { api, type SshError } from "./api";
import { attempt, toast } from "./state.svelte";
import { Turns } from "./turns";

type KeyError = Extract<SshError, { kind: "host_key_unknown" | "host_key_changed" }>;

export const prompt = $state({ error: null as KeyError | null, resolve: null as ((ok: boolean) => void) | null });

interface Asked {
  error: KeyError;
  resolve: (ok: boolean) => void;
}

/** La direccion y la huella que se aceptaria. */
const idOf = (e: KeyError) => `${e.addr} ${e.kind === "host_key_unknown" ? e.fingerprint : e.got}`;
/** Lo que se acepto mientras otros esperaban: varios hosts pueden pasar por el mismo salto. */
const trusted = new Set<string>();

// Con "Open all" en un grupo llegan varias a la vez: de a una. Si no, la segunda tapaba a la primera
// (que quedaba conectando para siempre) y "Trust" podia aceptar un host que no era el que se leyo.
const turns = new Turns<Asked>(
  ({ error, resolve }) => {
    prompt.error = error;
    prompt.resolve = (ok) => {
      prompt.error = null;
      prompt.resolve = null;
      if (ok) trusted.add(idOf(error));
      resolve(ok);
      turns.done();
    };
  },
  ({ error, resolve }) => {
    const known = trusted.has(idOf(error));
    if (known) resolve(true);
    return known;
  },
);

function ask(error: KeyError): Promise<boolean> {
  // Preguntan de nuevo por algo aceptado antes (se borro la huella, volvio a cambiar): vale solo para
  // los que ya esperaban.
  trusted.delete(idOf(error));
  return new Promise((resolve) => turns.add({ error, resolve }));
}

/** Confirma la huella de un error de host (desde una alerta). */
export async function confirmKey(error: KeyError): Promise<boolean> {
  if (!(await ask(error))) return false;
  const fp = error.kind === "host_key_unknown" ? error.fingerprint : error.got;
  const alg = error.kind === "host_key_unknown" ? error.algorithm : "";
  return attempt(() => api.hostTrust(error.addr, fp, alg));
}

/** Prueba la conexion hasta que anda o la persona cancela. Devuelve si quedo lista. */
/** `why`, si se pasa, recibe el motivo de la falla y el host de la cadena donde fallo. */
export async function testHost(name: string, quiet = false, why?: (text: string, at?: string) => void): Promise<boolean> {
  for (let i = 0; i < 4; i++) {
    let res: SshError | null;
    try {
      res = await api.hostTest(name);
    } catch (e) {
      toast(String(e), true);
      why?.(String(e));
      return false;
    }
    if (!res) {
      if (!quiet) toast(`${name}: connection OK`);
      return true;
    }
    if (res.kind === "auth" || res.kind === "connect") {
      const text = res.kind === "auth" ? `${res.user}@${res.host}: authentication failed (${res.detail})` : `${res.host}: ${res.detail}`;
      if (!quiet) toast(text, true);
      why?.(text, res.host);
      return false;
    }
    if (!(await confirmKey(res))) {
      why?.(`${res.host}: the host key was not accepted`, res.host);
      return false;
    }
  }
  return false;
}
