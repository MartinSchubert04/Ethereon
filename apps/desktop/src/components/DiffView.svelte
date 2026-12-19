<script lang="ts">
  // A unified diff: added lines in --ok, removed ones in --danger, hunk headers and notes faint.
  // Used by the approval card of an upload and by the agent's changes (see capsule.rs).
  let { diff }: { diff: string } = $props();

  const lines = $derived(diff.replace(/\n$/, "").split("\n"));
  // The `---` / `+++` file names come before the first hunk: they are headers, not changes.
  const firstHunk = $derived(lines.findIndex((l) => l.startsWith("@@")));
  const kind = (l: string, i: number) =>
    i < firstHunk || l.startsWith("@@") || l.startsWith("#") || l.startsWith("\\") ? "meta" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : "";
</script>

<div class="diff mono">
  {#each lines as l, i (i)}<div class={kind(l, i)}>{l || " "}</div>{/each}
</div>

<style>
  .diff {
    max-height: 260px;
    overflow: auto;
    padding: 6px 0;
    border-radius: var(--radius-sm);
    background: var(--panel-2);
    border: var(--border) solid var(--line);
    font-size: 12px;
    line-height: 1.5;
  }
  .diff > div {
    padding: 0 10px;
    white-space: pre;
    width: max-content;
    min-width: 100%;
  }
  .add {
    color: var(--ok);
    background: color-mix(in srgb, var(--ok) 9%, transparent);
  }
  .del {
    color: var(--danger);
    background: color-mix(in srgb, var(--danger) 9%, transparent);
  }
  .meta {
    color: var(--text-3);
  }
</style>
