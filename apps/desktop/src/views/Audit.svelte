<script lang="ts">
  import { Download, RefreshCw, ShieldCheck } from "@lucide/svelte";
  import { listen } from "@tauri-apps/api/event";
  import { save } from "@tauri-apps/plugin-dialog";
  import { onDestroy } from "svelte";
  import { api, type AuditEntry } from "../lib/api";
  import { attempt, toast } from "../lib/state.svelte";
  import { human } from "../components/FilePanel.svelte";

  let query = $state("");
  let rows = $state<AuditEntry[]>([]);
  /** La fila abierta, por lo que es y no por su lugar: las nuevas entran arriba. */
  let open = $state<string | null>(null);
  const idOf = (r: AuditEntry) => [r.ts, r.device, r.host, r.command, r.decision].join("\n");

  let turn = 0;
  async function load() {
    const mine = ++turn;
    const r = await api.auditSearch(query);
    if (mine === turn) rows = r;
  }
  load();
  // Cada busqueda lee todo el archivo: se espera a que se deje de escribir (o de llegar actividad).
  let timer: ReturnType<typeof setTimeout> | undefined;
  const soon = () => {
    clearTimeout(timer);
    timer = setTimeout(load, 150);
  };
  // Se actualiza sola cuando el agente corre algo.
  const un = listen("activity", soon);
  onDestroy(() => {
    clearTimeout(timer);
    un.then((f) => f());
  });

  async function verify() {
    try {
      toast(await api.auditVerify());
    } catch (e) {
      toast(String(e), true);
    }
  }

  async function exportLog() {
    const path = await save({
      defaultPath: "ethereon-audit.csv",
      filters: [
        { name: "CSV", extensions: ["csv"] },
        { name: "JSON lines", extensions: ["jsonl"] },
      ],
    });
    if (path) attempt(() => api.auditExport(path), "Exported");
  }

  const tone = (d: string) =>
    d === "allowed" || d === "approved" ? "ok" : d === "denied" || d === "rejected" || d === "error" ? "bad" : "warn";
  const time = (iso: string) => new Date(iso).toLocaleString();
</script>

<div class="page">
  <div class="page-head">
    <h1>Audit</h1>
    <span class="sub">Every agent request and every terminal you open.</span>
    <span class="grow"></span>
    <input class="q" placeholder="Search host, command, device..." bind:value={query} oninput={soon} />
    <button class="icon-btn" title="Reload" onclick={load}><RefreshCw size={14} /></button>
    <button class="btn" onclick={verify}><ShieldCheck size={14} /> Verify</button>
    <button class="btn" onclick={exportLog}><Download size={14} /> Export</button>
  </div>

  {#if !rows.length}
    <div class="empty"><h3>Nothing here yet</h3></div>
  {:else}
    <div class="card">
      <table class="list">
        <thead><tr><th>Time</th><th>Device</th><th>Host</th><th>Command</th><th>Result</th><th>Exit</th><th>ms</th></tr></thead>
        <tbody>
          {#each rows as r}
            <tr class="click" onclick={() => (open = open === idOf(r) ? null : idOf(r))}>
              <td class="faint nowrap">{time(r.ts)}</td>
              <td class="muted">{r.device}</td>
              <td>{r.host}</td>
              <td class="mono cmd ellipsis">{#if r.sudo}<span class="chip bad">sudo</span> {/if}{r.command}</td>
              <td><span class="chip {tone(r.decision)}">{r.decision}</span></td>
              <td class="mono">{r.exit_code ?? ""}</td>
              <td class="mono faint">{r.duration_ms ?? ""}</td>
            </tr>
            {#if open === idOf(r)}
              <tr class="detail">
                <td colspan="7">
                  <div class="kv">
                    {#if r.reason}<span>Reason</span><span>{r.reason}</span>{/if}
                    {#if r.detail}<span>Detail</span><span>{r.detail}</span>{/if}
                    {#if r.approved_by}<span>Approved by</span><span>{r.approved_by}</span>{/if}
                    {#if r.client}<span>From</span><span class="mono">{r.client}</span>{/if}
                    {#if r.bytes != null}<span>File size</span><span>{human(r.bytes)}</span>{/if}
                    {#if r.output_sha256}<span>{r.bytes != null ? "File SHA-256" : "Output SHA-256"}</span><span class="mono">{r.output_sha256}</span>{/if}
                    {#if r.masked}<span>Masked</span><span>{r.masked} secrets replaced by ***</span>{/if}
                  </div>
                  {#if r.output}<pre>{r.output}</pre>{/if}
                </td>
              </tr>
            {/if}
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>

<style>
  .q {
    width: 260px;
  }
  .cmd {
    max-width: 380px;
  }
  .nowrap {
    white-space: nowrap;
  }
  .detail td {
    background: var(--panel-2);
  }
  .kv {
    display: grid;
    grid-template-columns: 130px 1fr;
    gap: 6px 12px;
    font-size: 12.5px;
    user-select: text;
  }
  .kv span:nth-child(odd) {
    color: var(--text-3);
  }
  pre {
    margin: 10px 0 0;
    padding: 10px;
    max-height: 260px;
    overflow: auto;
    background: var(--term-bg);
    color: var(--term-fg);
    border-radius: var(--radius-sm);
    user-select: text;
  }
</style>
