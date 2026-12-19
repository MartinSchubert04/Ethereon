<script lang="ts">
  // What a rule change would have done to the agent's past requests (see learn.rs): prompts
  // saved, refusals that become automatic, and the requests it gets wrong, listed.
  import type { Backtest, Replay } from "../lib/api";

  let { bt }: { bt: Backtest } = $props();

  const day = (iso: string) => new Date(iso).toLocaleDateString([], { month: "short", day: "numeric" });
  const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
</script>

{#snippet rows(list: Replay[], total: number)}
  <div class="rows">
    {#each list as r, i (i)}
      <div class="r">
        <span class="mono cmd" title={r.command}>{r.command}</span>
        <span class="faint">{r.host} · {r.decision} · {day(r.ts)}</span>
      </div>
    {/each}
    {#if total > list.length}<div class="faint">and {total - list.length} more</div>{/if}
  </div>
{/snippet}

<div class="bt">
  {#if !bt.replayed}
    <div class="faint">No past requests from the agent on these hosts yet.</div>
  {:else}
    <div class="faint">Replayed {plural(bt.replayed, "past request", "past requests")}{bt.since ? ` since ${day(bt.since)}` : ""}:</div>
    <div class="stats">
      {#if bt.saved}<span class="stat ok">{plural(bt.saved, "prompt", "prompts")} saved</span>{/if}
      {#if bt.caught}<span class="stat ok">{plural(bt.caught, "refusal", "refusals")} made automatic</span>{/if}
      {#if bt.more_prompts}<span class="stat warn">{plural(bt.more_prompts, "more prompt", "more prompts")}</span>{/if}
      {#if bt.let_through_total}<span class="stat bad">{bt.let_through_total} refused would have run</span>{/if}
      {#if bt.blocked_total}<span class="stat bad">{bt.blocked_total} that ran would be blocked</span>{/if}
      {#if !bt.saved && !bt.caught && !bt.more_prompts && !bt.let_through_total && !bt.blocked_total}<span class="stat">No change</span>{/if}
    </div>
    {#if bt.let_through.length}
      <div class="label bad">A person refused these (or nobody answered); they would have run:</div>
      {@render rows(bt.let_through, bt.let_through_total)}
    {/if}
    {#if bt.blocked.length}
      <div class="label bad">These ran or were approved; they would be refused:</div>
      {@render rows(bt.blocked, bt.blocked_total)}
    {/if}
  {/if}
</div>

<style>
  .bt {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12.5px;
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .stat {
    padding: 2px 9px;
    border-radius: 999px;
    border: var(--border) solid var(--line);
    background: var(--panel-2);
    color: var(--text-2);
  }
  .stat.ok {
    color: var(--ok);
  }
  .stat.warn {
    color: var(--warn);
  }
  .stat.bad,
  .label.bad {
    color: var(--danger);
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding-left: 8px;
    border-left: 2px solid color-mix(in srgb, var(--danger) 50%, var(--line));
  }
  .r {
    display: flex;
    gap: 10px;
    align-items: baseline;
    min-width: 0;
  }
  .cmd {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .r .faint {
    flex: none;
  }
</style>
