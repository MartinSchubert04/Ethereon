<script lang="ts">
  // Los pedidos que esperan aprobacion, con sus acciones. Se usa en la vista Approvals y en
  // la pestaña o panel de aprobaciones (que se puede sacar a otra ventana o poner al lado de
  // una terminal). `compact`: para un panel angosto, con menos aire. Un pedido de archivo
  // (`a.file`) muestra que archivo, en que direccion y de que tamano, y solo se aprueba o
  // se rechaza: no hay comando que editar ni patron de sesion.
  //
  // Un pedido que solo lee (`a.read_only`) se puede aprobar con "Allow reads for N min": lo
  // que solo lee en ese host corre sin preguntar esos minutos (ver broker.rs). Los minutos se
  // recuerdan en el vault; arriba de la lista se ven las ventanas abiertas, con Stop.
  import { Eye, FileDown, FileUp, Inbox, TriangleAlert } from "@lucide/svelte";
  import { human } from "./FilePanel.svelte";
  import Odometer from "./Odometer.svelte";
  import { api, type Approval } from "../lib/api";
  import { app, attempt } from "../lib/state.svelte";
  import { flip } from "svelte/animate";
  import { slide } from "svelte/transition";
  import { flipMs, rise } from "../lib/motion";

  let { compact = false }: { compact?: boolean } = $props();

  // Texto editado y patron por pedido (se pierden si el pedido se va).
  const edits = $state<Record<number, string>>({});
  const patterns = $state<Record<number, string>>({});
  const notes = $state<Record<number, string>>({});

  const cmd = (a: Approval) => edits[a.id] ?? a.command;

  // Los minutos de "Allow reads for": los ultimos que se usaron, hasta que se escriba otro.
  let typedMins = $state<number | null>(null);
  const mins = $derived(typedMins ?? app.snap?.settings.read_window_minutes ?? 15);
  // La edad se recalcula cada segundo pero avanza de a 5 s (cada pedido en su propio
  // compas), y el numero gira al cambiar (Odometer).
  let now = $state(Date.now());
  $effect(() => {
    if (!app.approvals.length && !app.readWindows.length) return;
    now = Date.now();
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const age = (iso: string) => {
    const s = Math.max(0, Math.floor((now - Date.parse(iso)) / 1000));
    return s < 60 ? `${s - (s % 5)}s ago` : `${Math.floor(s / 60)}m ago`;
  };

  function approve(a: Approval) {
    const c = cmd(a).trim();
    attempt(() => api.resolve(a.id, c === a.command ? { action: "approve" } : { action: "approve_edited", command: c }));
  }
  function approvePattern(a: Approval) {
    const p = (patterns[a.id] ?? a.command).trim();
    attempt(() => api.resolve(a.id, { action: "approve_pattern", pattern: p }), `Allowed "${p}" for this session`);
  }
  async function allowReads(a: Approval) {
    const m = Math.min(1440, Math.max(1, Math.round(mins || 0)));
    const ok = await attempt(() => api.resolve(a.id, { action: "approve_read_only", minutes: m }), `Reads on ${a.host} run without asking for ${m} min`);
    if (ok) typedMins = null;
  }
  function minsKey(e: KeyboardEvent, a: Approval) {
    if (e.key !== "Enter" || e.isComposing || e.repeat) return;
    e.preventDefault();
    allowReads(a);
  }
  /** Las ventanas que siguen abiertas, con los minutos que les quedan (redondeado arriba). */
  const windows = $derived(
    app.readWindows
      .map((w) => ({ host: w.host, left: Math.ceil((Date.parse(w.until) - now) / 60000) }))
      .filter((w) => w.left > 0),
  );
  function reject(a: Approval) {
    attempt(() => api.resolve(a.id, { action: "reject", note: notes[a.id] }));
  }
  /** Enter en la nota rechaza con esa nota (sin ir al boton). */
  function noteKey(e: KeyboardEvent, a: Approval) {
    if (e.key !== "Enter" || e.isComposing || e.repeat) return;
    e.preventDefault();
    reject(a);
  }
</script>

{#if windows.length}
  <div class="windows" class:compact>
    {#each windows as w (w.host)}
      <div class="window" transition:slide={{ duration: flipMs() }}>
        <Eye size={15} />
        <span class="grow">Read-only commands on <b>{w.host}</b> run without asking · <Odometer text={`${w.left} min left`} /></span>
        <button class="btn" onclick={() => attempt(() => api.readWindowClose(w.host))}>Stop</button>
      </div>
    {/each}
  </div>
{/if}
{#if !app.approvals.length}
  <div class="empty" class:compact>
    <Inbox size={compact ? 24 : 30} />
    <h3>Nothing waiting</h3>
    <div>When something arrives, Ethereon comes to the front with a desktop notification and a sound (volume in Settings).</div>
  </div>
{:else}
  <div class="stack">
    {#each app.approvals as a (a.id)}
      <div class="card item" class:compact in:rise out:slide={{ duration: flipMs() }} animate:flip={{ duration: flipMs() }}>
        <div class="row head">
          <b>{a.host}</b>
          {#if a.env !== "none"}<span class="chip {a.env}">{a.env}</span>{/if}
          {#if a.sudo}<span class="chip bad">sudo</span>{/if}
          <span class="grow"></span>
          <span class="faint">{a.device} · <Odometer text={age(a.created)} /></span>
        </div>
        {#if a.reason}<div class="reason">"{a.reason}"</div>{/if}
        {#each a.warnings as w}
          <div class="warn"><TriangleAlert size={14} /> {w}</div>
        {/each}
        {#if a.file}
          {@const f = a.file}
          <div class="file">
            {#if f.direction === "download"}<FileDown size={18} />{:else}<FileUp size={18} />{/if}
            <div class="what">
              <div><b>{f.direction === "download" ? "Download" : "Upload"}</b> · {human(f.size)}{#if f.replaces} · <span class="replace">replaces the existing file</span>{/if}</div>
              <div class="mono path">{f.path}</div>
              {#if f.local}<div class="faint">From this PC: <span class="mono">{f.local}</span></div>{/if}
              {#if f.direction === "download"}<div class="faint">The agent gets the text with secrets masked.</div>{/if}
            </div>
          </div>
          <div class="row actions">
            <button class="btn primary" onclick={() => approve(a)}>Approve</button>
            {#if a.read_only}
              <span class="reads" title="Approves this and lets read-only commands and downloads on {a.host} run without asking for these minutes. Commands that change something, sudo and uploads still ask.">
                <button class="btn" onclick={() => allowReads(a)}>Allow reads for</button>
                <input type="number" class="mins" min="1" max="1440" aria-label="Minutes" value={mins} oninput={(e) => (typedMins = e.currentTarget.valueAsNumber)} onkeydown={(e) => minsKey(e, a)} />
                <span class="faint">min</span>
              </span>
            {/if}
            <span class="grow"></span>
            <input class="note" placeholder="Note for the agent" title="Enter rejects with this note" value={notes[a.id] ?? ""} oninput={(e) => (notes[a.id] = e.currentTarget.value)} onkeydown={(e) => noteKey(e, a)} />
            <button class="btn danger" onclick={() => reject(a)}>Reject</button>
          </div>
        {:else}
        <textarea
          class="mono cmd"
          value={cmd(a)}
          oninput={(e) => (edits[a.id] = e.currentTarget.value)}
          spellcheck="false"
        ></textarea>
        <div class="row actions">
          <button class="btn primary" onclick={() => approve(a)}>
            {cmd(a).trim() === a.command ? "Approve" : "Approve edited"}
          </button>
          {#if a.read_only}
            <span class="reads" title="Approves this and lets read-only commands and downloads on {a.host} run without asking for these minutes. Commands that change something, sudo and uploads still ask.">
              <button class="btn" onclick={() => allowReads(a)}>Allow reads for</button>
              <input type="number" class="mins" min="1" max="1440" aria-label="Minutes" value={mins} oninput={(e) => (typedMins = e.currentTarget.valueAsNumber)} onkeydown={(e) => minsKey(e, a)} />
              <span class="faint">min</span>
            </span>
          {/if}
          <input
            class="mono pattern"
            value={patterns[a.id] ?? a.command}
            oninput={(e) => (patterns[a.id] = e.currentTarget.value)}
            title="Commands matching this pattern (* = anything) run without asking for the rest of this agent session"
          />
          <button class="btn" onclick={() => approvePattern(a)}>Allow pattern this session</button>
          <span class="grow"></span>
          <input class="note" placeholder="Note for the agent" title="Enter rejects with this note" value={notes[a.id] ?? ""} oninput={(e) => (notes[a.id] = e.currentTarget.value)} onkeydown={(e) => noteKey(e, a)} />
          <button class="btn danger" onclick={() => reject(a)}>Reject</button>
        </div>
        {/if}
      </div>
    {/each}
  </div>
{/if}

<style>
  .item {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .item.compact {
    padding: 12px;
    gap: 8px;
  }
  .head b {
    font-size: 14px;
  }
  .reason {
    color: var(--text-2);
    font-style: italic;
  }
  .warn {
    display: flex;
    gap: 7px;
    align-items: center;
    color: var(--warn);
    font-size: 12.5px;
  }
  /* Crece con el comando, contando las lineas que se cortan: uno corto queda chico y uno
     largo se lee entero. Con tope (unas 14 lineas, menos en una ventana baja) para los que
     traen base64 o similar: de ahi en mas, scroll. */
  .cmd {
    field-sizing: content;
    min-height: 44px;
    max-height: min(300px, 45vh);
  }
  .file {
    display: flex;
    gap: 10px;
    align-items: flex-start;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--panel-2);
    border: var(--border) solid var(--line);
    color: var(--text);
  }
  .file :global(svg) {
    flex: none;
    margin-top: 1px;
    color: var(--accent);
  }
  .what {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .path {
    word-break: break-all;
  }
  .replace {
    color: var(--warn);
  }
  .actions {
    flex-wrap: wrap;
  }
  .pattern {
    width: 220px;
  }
  .reads {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .mins {
    width: 64px;
  }
  .windows {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-bottom: 12px;
  }
  .windows.compact {
    margin-bottom: 8px;
  }
  .window {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 8px 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--panel-2);
    border: var(--border) solid var(--line);
    color: var(--text-2);
  }
  .window :global(svg) {
    flex: none;
    color: var(--accent);
  }
  .window b {
    color: var(--text);
  }
  .note {
    width: 180px;
  }
  /* Angosto: los campos ocupan lo que haya en vez de un ancho fijo. */
  .compact .pattern,
  .compact .note {
    flex: 1 1 140px;
    width: auto;
    min-width: 0;
  }
  .empty.compact {
    padding: 28px 12px;
  }
</style>
