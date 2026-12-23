<script lang="ts">
  // Una shell local dibujada por Etherm, la terminal nativa: en vez de xterm, una ventana de
  // Etherm encima de esta caja (ver lib/etherm.svelte.ts). Se comporta como TermPane: el nombre
  // de la pestaña sale de la carpeta, la pestaña se cierra cuando la shell termina, y al
  // mudarse a otra pestaña, panel o ventana sigue la misma shell.
  import { onDestroy, onMount, untrack } from "svelte";
  import { api, errText, type EthermEvent } from "../lib/api";
  import { app, closeMember, closeTab, leaving, toast, type TermTab } from "../lib/state.svelte";
  import { closeLeaf } from "../lib/tiles.svelte";
  import { cwdWatcher } from "../lib/cwd";
  import { staying } from "../lib/live";
  import { claim, close, forget, hereAlready, rectOf, release } from "../lib/etherm.svelte";

  let { tab, active, bare = false, shown = active }: { tab: TermTab; active: boolean; bare?: boolean; shown?: boolean } = $props();

  let el: HTMLDivElement;
  /** El panel de Etherm que dibuja este (0 = ninguno todavia, o se perdio). */
  let id = 0;
  let owner: symbol | null = null;
  let phase = $state<"starting" | "ready" | "ended">("starting");
  let why = $state("");
  let gone = false;

  // Igual que TermPane: el registro actual de este panel, por clave (cambia al pasar a mosaico).
  const key = untrack(() => tab.key);
  function me(): TermTab {
    for (const t of app.terms) {
      if (t.key === key && !t.layout) return t;
      const m = t.members?.find((x) => x.key === key);
      if (m) return m;
    }
    return tab;
  }
  const seenCwd = cwdWatcher(me);

  /** La pestaña de arriba que contiene a este panel. */
  const top = () => app.terms.find((t) => t.key === key || t.members?.some((m) => m.key === key));

  function on(e: EthermEvent) {
    if (e.ev === "ready") {
      phase = "ready";
      me().alive = true;
    } else if (e.ev === "cwd") {
      // La pestaña de settings se llama asi, no como la carpeta de la shell que tiene debajo.
      if (!me().ethermSettings) seenCwd(e.path);
    }
    else if (e.ev === "focus") pickedHere();
    else if (e.ev === "exit") {
      // Si no llego a arrancar (Etherm avisa "error" y despues "exit" -1), la pestaña queda
      // con el error, para poder leerlo y reintentar.
      if (phase === "ready") shellEnded();
      else failed();
    }
    else if (e.ev === "error") {
      if (phase !== "ready") ended(e.message);
      else toast(`Etherm: ${e.message}`, true);
    } else if (e.ev === "gone") {
      forget(id);
      lost();
      ended("Etherm stopped.");
    }
  }

  /** Se hizo clic en el panel: pasa a ser el activo, y lo que estaba abierto en la interfaz
   *  (menus, New tab) se cierra como con un clic afuera. */
  function pickedHere() {
    const t = top();
    if (t?.layout) t.focus = key;
    else if (t?.members) t.activeMember = key;
    if (t) app.activeTerm = t.key;
    app.view = "terminal";
    app.quickOpen = false;
    el?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true }));
  }

  /** La shell termino: se cierra el panel y su lugar, como al cerrarlo a mano. */
  function shellEnded() {
    const was = id;
    lost();
    if (was) close(was);
    const t = top();
    if (!t) return;
    if (t.layout) closeLeaf(t, key);
    else if (t.members) closeMember(t, key);
    else closeTab(key);
    // Bloqueada: la pestaña queda, con la shell terminada.
    if (top()) ended(me().ethermSettings ? "Etherm settings closed." : "The shell ended.");
  }

  /** La shell no arranco: se cierra el panel de Etherm, la pestaña queda con el motivo. */
  function failed() {
    const was = id;
    lost();
    if (was) close(was);
    ended(why || "The shell could not start.");
  }

  function lost() {
    id = 0;
    owner = null;
    me().eid = undefined;
  }

  function ended(text: string) {
    phase = "ended";
    why = text;
    me().alive = false;
  }

  /** Abre el panel: toma el que trae la pestaña (de otro panel o de otra ventana) o uno nuevo. */
  async function start() {
    if (id) failed(); // "Reopen" antes de que Etherm avisara el final del anterior
    phase = "starting";
    why = "";
    const m = me();
    const rect = rectOf(el);
    // Se abre (o se muda) oculto: lo muestra la medicion de lib/etherm cuando la interfaz ya
    // pinto esta caja (ver SHOW_AFTER).
    const visible = false;
    if (m.eid) {
      const eid = m.eid;
      // De otro panel de esta ventana: ya esta aca, solo cambia de caja.
      if (hereAlready(eid)) {
        id = eid;
        owner = claim(id, el, () => shown, on);
        phase = "ready";
        return;
      }
      // De otra ventana: Etherm lo muda a esta (y avisa "ready" otra vez).
      try {
        await api.ethermPaneAttach(eid, rect, visible);
        if (gone) return;
        id = eid;
        owner = claim(id, el, () => shown, on, { rect, visible });
        return;
      } catch {
        m.eid = undefined; // ya no existe: uno nuevo
      }
    }
    try {
      const shell = m.local && m.local !== "default" ? m.local : null;
      // Rust lo da solo si la ventana es la activa (nunca se le saca el teclado a otra app).
      const focus = active;
      const nid = await api.ethermPaneOpen(shell, m.cwd ?? null, rect, visible, focus, !!m.ethermSettings);
      if (gone) return close(nid);
      id = nid;
      me().eid = nid;
      owner = claim(id, el, () => shown, on, { rect, visible });
    } catch (e) {
      ended(errText(e));
    }
  }

  // El foco: al pasar a ser la terminal activa, o cuando la interfaz lo devuelve (focusTick:
  // otra pestaña, se cerro New tab). Se pide ya, en el mismo cambio: Rust lo manda solo si la
  // ventana es la activa (nunca se lo saca a otra app) y Etherm, si el panel todavia esta oculto,
  // se lo da al mostrarlo. Antes se preguntaba aca con `isFocused` de Tauri, que da `false`
  // cuando el foco esta en el WebView o en un panel: casi nunca se pedia, y despues de Ctrl+Tab
  // la pestaña de Etherm quedaba elegida con el teclado en la interfaz.
  $effect(() => {
    void app.focusTick;
    if (!active || phase !== "ready" || app.quickOpen) return;
    untrack(() => {
      if (id) api.ethermPaneFocus(id).catch(() => {});
    });
  });

  onMount(() => {
    start();
  });

  onDestroy(() => {
    gone = true;
    if (!id || !owner) return;
    // Se esta mudando (a otra pestaña, panel o ventana): el panel espera a quien lo tome.
    const m = me();
    release(id, owner, staying.delete(id) || !!m.moving || (m.sid != null && leaving.has(m.sid)));
  });
</script>

<div class="pane" class:bare>
  <div class="term card">
    <div class="host etherm-pane" bind:this={el} data-etherm-key={key}>
      {#if phase === "starting"}
        <div class="state faint">Starting Etherm...</div>
      {:else if phase === "ended"}
        <div class="state">
          <span>{why}</span>
          <button class="btn sm" onclick={start}>Reopen</button>
        </div>
      {/if}
    </div>
  </div>
</div>

<style>
  .pane {
    height: 100%;
    padding: 12px;
  }
  /* Sin relleno: Etherm dibuja el suyo, su ventana va justo adentro del borde. */
  .term {
    height: 100%;
    padding: 0;
    background: var(--term-bg);
    overflow: hidden;
  }
  .host {
    height: 100%;
    position: relative;
  }
  .bare {
    padding: 0;
  }
  .bare .term {
    padding: 0;
    border: 0;
    border-radius: 0;
    box-shadow: none;
    clip-path: none;
    background: transparent;
  }
  /* Lo que se ve mientras Etherm todavia no dibujo (o si se cerro): debajo de su ventana. */
  .state {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .state.faint {
    color: var(--text-3);
    /* Lo comun es que Etherm tape esto en unos cuadros: el texto sale solo si tarda. */
    animation: late 0.15s 0.4s both;
  }
  @keyframes late {
    from {
      opacity: 0;
    }
  }
</style>
