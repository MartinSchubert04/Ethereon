<script lang="ts">
  // What agents changed on SSH hosts (see capsule.rs): the files each command or upload
  // changed, with their diff, and Undo while it can be undone. Undo refuses when a file changed
  // again since; then "Undo anyway" puts the copy back over it. A command that could cut
  // access ran as commit confirmed: if Ethereon could not log in again, it shows as reverting
  // until the server puts it back.
  import { ChevronRight, RotateCcw, Unplug } from "@lucide/svelte";
  import DiffView from "./DiffView.svelte";
  import { api, type Change, type UndoResult } from "../lib/api";
  import { app, attempt, toast } from "../lib/state.svelte";
  import { slide } from "svelte/transition";
  import { flipMs } from "../lib/motion";

  let { compact = false }: { compact?: boolean } = $props();

  /** Files that changed again since, per change: the last undo stopped there. */
  const conflicts = $state<Record<number, string[]>>({});
  let busy = $state<number | null>(null);

  const time = (iso: string) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const stateText = (c: Change) =>
    ({
      open: `can undo until ${time(c.undo_until)}`,
      reverting: `the server puts it back at ${c.revert_at ? time(c.revert_at) : "any moment"}`,
      reverted: "put back by the server",
      undone: "undone",
      expired: "can no longer be undone",
    })[c.state];
  const stateClass = (c: Change) => ({ open: "ok", reverting: "warn", reverted: "warn", undone: "", expired: "" })[c.state];

  async function undo(c: Change, force = false) {
    busy = c.id;
    let r: UndoResult | undefined;
    const ok = await attempt(async () => (r = await api.changeUndo(c.id, force)));
    busy = null;
    if (!ok || !r) return;
    if (r.done) {
      delete conflicts[c.id];
      toast(r.failed.length ? `Undone on ${c.host}, except ${r.failed.join(", ")}` : `Undone on ${c.host}`, r.failed.length > 0);
    } else {
      conflicts[c.id] = r.changed_since;
    }
  }
</script>

{#if app.changes.length}
  <section class="changes" class:compact>
    <div class="title">
      <h2>Changes</h2>
      <span class="sub">Files agents changed on your hosts. Each one can be undone for an hour.</span>
    </div>
    <div class="stack">
      {#each app.changes as c (c.id)}
        <div class="card item" class:compact transition:slide={{ duration: flipMs() }}>
          <div class="row head">
            <b>{c.host}</b>
            {#if c.sudo}<span class="chip bad">sudo</span>{/if}
            <span class="state {stateClass(c)}">{stateText(c)}</span>
            <span class="grow"></span>
            <span class="faint">{c.device} · {time(c.ts)}</span>
          </div>
          <div class="mono cmd" title={c.command}>{c.command}</div>
          {#if c.lockout.length}
            <div class="lock"><Unplug size={14} /> Commit confirmed ({c.lockout.join(", ")})</div>
          {/if}
          {#each c.files as f (f.path)}
            {@const open = f.diff && (f.now === "modified" || f.now === "created" || f.now === "deleted" || f.now === "permissions")}
            <details class="file" open={c.files.length === 1 && !!open}>
              <summary>
                <ChevronRight size={14} class="chev" />
                <span class="mono path">{f.path}</span>
                <span class="now {f.now.replace(' ', '-')}">{f.now}</span>
                {#if f.added || f.removed}<span class="mono counts"><span class="add">+{f.added}</span> <span class="del">−{f.removed}</span></span>{/if}
              </summary>
              {#if f.diff}<DiffView diff={f.diff} />{:else}<div class="faint none">No diff to show.</div>{/if}
            </details>
          {/each}
          {#if c.untracked.length}<div class="faint">Not followed (no undo): <span class="mono">{c.untracked.join(", ")}</span></div>{/if}
          {#if conflicts[c.id]?.length && c.state === "open"}
            <div class="warn">Changed again since: <span class="mono">{conflicts[c.id].join(", ")}</span>. Undo would put the old copy over that.</div>
          {/if}
          {#if c.state === "open" && c.files.some((f) => f.before === "file" || f.before === "absent")}
            <div class="row actions">
              {#if conflicts[c.id]?.length}
                <button class="btn danger" disabled={busy === c.id} onclick={() => undo(c, true)}><RotateCcw size={14} /> Undo anyway</button>
              {:else}
                <button class="btn" disabled={busy === c.id} onclick={() => undo(c)}><RotateCcw size={14} /> Undo</button>
              {/if}
            </div>
          {/if}
        </div>
      {/each}
    </div>
  </section>
{/if}

<style>
  .changes {
    margin-top: 26px;
  }
  .changes.compact {
    margin-top: 18px;
  }
  .title {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 4px 12px;
    margin-bottom: 10px;
  }
  .title h2 {
    margin: 0;
    font-size: 15px;
  }
  .title .sub {
    color: var(--text-3);
    font-size: 12.5px;
  }
  .item {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .item.compact {
    padding: 12px;
  }
  .state {
    font-size: 12px;
    color: var(--text-3);
  }
  .state.ok {
    color: var(--ok);
  }
  .state.warn {
    color: var(--warn);
  }
  .cmd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .lock,
  .warn {
    display: flex;
    gap: 7px;
    align-items: center;
    flex-wrap: wrap;
    color: var(--warn);
    font-size: 12.5px;
  }
  .warn .mono {
    word-break: break-all;
  }
  .file {
    display: flex;
    flex-direction: column;
  }
  .file summary {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    list-style: none;
    padding: 3px 0;
    min-width: 0;
  }
  .file summary::-webkit-details-marker {
    display: none;
  }
  .file :global(.chev) {
    flex: none;
    color: var(--text-3);
    transition: transform 0.15s;
  }
  .file[open] :global(.chev) {
    transform: rotate(90deg);
  }
  .file[open] summary {
    margin-bottom: 6px;
  }
  .path {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .now {
    flex: none;
    font-size: 11.5px;
    padding: 1px 7px;
    border-radius: 999px;
    border: var(--border) solid var(--line);
    color: var(--text-2);
  }
  .now.created {
    color: var(--ok);
  }
  .now.deleted {
    color: var(--danger);
  }
  .now.modified,
  .now.permissions {
    color: var(--warn);
  }
  .counts {
    flex: none;
    font-size: 12px;
  }
  .add {
    color: var(--ok);
  }
  .del {
    color: var(--danger);
  }
  .none {
    padding-left: 22px;
  }
</style>
