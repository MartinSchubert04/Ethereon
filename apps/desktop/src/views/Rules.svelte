<script lang="ts">
  // The global forbidden list, a command tester, and rules suggested from what people approved
  // and refused in Approval mode, each with its backtest (see learn.rs).
  import { Lightbulb } from "@lucide/svelte";
  import { api, errText, MODE_LABEL, type Suggestion } from "../lib/api";
  import { app, attempt } from "../lib/state.svelte";
  import BacktestView from "../components/BacktestView.svelte";
  import Select from "../components/Select.svelte";

  let deny = $state((app.snap?.denylist ?? []).join("\n"));
  let host = $state(app.snap?.hosts[0]?.name ?? "");
  let command = $state("");
  let result = $state<{ verdict: string; detail: string } | null>(null);

  const dirty = $derived(deny !== (app.snap?.denylist ?? []).join("\n"));

  async function save() {
    await attempt(() => api.denylistSave(deny.split("\n")), "Rules saved");
  }

  let suggestions = $state<Suggestion[] | null>(null);
  let suggestError = $state("");
  async function loadSuggestions() {
    try {
      suggestions = await api.learnSuggestions();
      suggestError = "";
    } catch (e) {
      suggestError = errText(e);
    }
  }
  // Again whenever the vault data changes (a rule was added here or in a host).
  $effect(() => {
    void app.snap;
    loadSuggestions();
  });
  const where = (s: Suggestion) => ("group" in s.target ? `group ${s.target.group}` : `host ${s.target.host}`);
  async function accept(s: Suggestion) {
    const what = s.kind === "auto_approve" ? "Runs without asking" : "Forbidden";
    await attempt(() => api.rulesApply(s.target, s.kind, s.rules), `${what} on ${where(s)}: ${s.rules.join(", ")}`);
  }

  async function test() {
    if (!host || !command.trim()) return;
    try {
      result = await api.policyTest(host, command);
    } catch (e) {
      result = { verdict: "deny", detail: String(e) };
    }
  }
</script>

<div class="page">
  <div class="page-head">
    <h1>Rules</h1>
    <span class="sub">What an agent can run. Hosts and groups pick a mode; this list applies everywhere.</span>
  </div>

  <div class="cols">
    <div class="stack">
      <div class="card box deny">
        <div class="row">
          <h3 class="grow">Always forbidden</h3>
          <button class="btn sm ghost" onclick={() => (deny = app.snap?.default_deny.join("\n") ?? "")}>Reset to defaults</button>
          <button class="btn sm primary" disabled={!dirty} onclick={save}>Save</button>
        </div>
        <textarea class="mono" bind:value={deny} spellcheck="false"></textarea>
        <div class="faint small">Checked on every part of the command: pipes, ;, &&, $( ), backticks, sh -c, sudo, xargs, find -exec.</div>
      </div>
    </div>

    <div class="stack">
      <div class="card box">
        <div class="row"><Lightbulb size={15} class="bulb" /><h3 class="grow">Suggested rules</h3></div>
        {#if suggestError}
          <div class="faint small">{suggestError}</div>
        {:else if suggestions === null}
          <div class="faint small">Reading the audit log…</div>
        {:else if !suggestions.length}
          <div class="faint small">Nothing to suggest yet. Suggestions come from what you approve and reject on hosts in Approval mode: a command approved three times and never refused, or refused twice and never approved.</div>
        {:else}
          {#each suggestions as s (where(s) + s.kind + s.rules.join("\n"))}
            <div class="sug">
              <div class="row sug-head">
                <span class="chip {s.kind === 'deny' ? 'bad' : ''}">{s.kind === "auto_approve" ? "Run without asking" : "Forbid"}</span>
                <span class="faint">on {where(s)}</span>
              </div>
              <div class="rules">{#each s.rules as r}<code>{r}</code>{/each}</div>
              <div class="faint small">From: {#each s.examples as e, i}<span class="mono">{e}</span>{i < s.examples.length - 1 ? ", " : ""}{/each}</div>
              <BacktestView bt={s.backtest} />
              <div class="row">
                <button class="btn sm primary" onclick={() => accept(s)}>Add rule</button>
              </div>
            </div>
          {/each}
        {/if}
      </div>

      <div class="card box">
        <h3>Try a command</h3>
        <div class="row">
          <div class="host"><Select bind:value={host} options={(app.snap?.hosts ?? []).map((h) => ({ value: h.name, label: h.name, hint: h.env === "none" ? "" : h.env }))} /></div>
          <input class="mono" placeholder="cat /etc/passwd | grep root" bind:value={command} onkeydown={(e) => e.key === "Enter" && test()} />
          <button class="btn" onclick={test}>Check</button>
        </div>
        {#if result}
          <div class="verdict {result.verdict}">
            <b>{result.verdict === "allow" ? "Runs" : result.verdict === "ask" ? "Asks you" : "Rejected"}</b>
            <span>{result.detail}</span>
          </div>
        {/if}
      </div>

      <div class="card box">
        <h3>Modes</h3>
        <div class="modes">
          <span class="chip">{MODE_LABEL.inspect}</span><span>Only what looks without changing anything (files, logs, oc get, curl GET, exec into a pod with such commands); never secrets.</span>
          <span class="chip">{MODE_LABEL.approval}</span><span>Every command waits for you in Approvals.</span>
          <span class="chip">{MODE_LABEL.guarded}</span><span>Anything not forbidden, without asking. For test machines.</span>
          <span class="chip bad">{MODE_LABEL.unrestricted}</span><span>Anything at all, forbidden list included. Output still masked and logged.</span>
          <span class="chip">{MODE_LABEL.off}</span><span>The agent does not see the host.</span>
        </div>
        <div class="faint small">Set them per group (Hosts → group pencil) or per host. Default is Approval.</div>
      </div>

      <div class="card box">
        <h3>Rule syntax</h3>
        <div class="syntax mono">
          <code>shutdown</code><span>the program (globs work: <code>mkfs*</code>)</span>
          <code>systemctl reboot|halt</code><span>subcommands, in order; <code>a|b</code> means either</span>
          <code>rm -r|--recursive -f</code><span>flags anywhere; <code>-r</code> also matches <code>-rf</code></span>
          <code>dd of=/dev/*</code><span>any argument matching the pattern</span>
          <code>find !-delete</code><span><code>!</code> means it must not be there</span>
          <code>path:.ssh</code><span>any argument or redirect touching that path</span>
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .cols {
    display: grid;
    grid-template-columns: minmax(300px, 1fr) minmax(320px, 1.1fr);
    gap: 16px;
    align-items: stretch;
  }
  /* La lista ocupa el alto de la columna de al lado (sin hueco abajo) y crece con lo que
     tiene, con un minimo para que se pueda editar comoda. */
  .cols > .stack:first-child {
    display: flex;
    flex-direction: column;
  }
  .deny {
    flex: 1;
  }
  .deny textarea {
    flex: 1;
    min-height: 320px;
    field-sizing: content;
    resize: none;
    line-height: 1.55;
  }
  .box {
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  h3 {
    margin: 0;
    font-size: 14px;
  }
  .small {
    font-size: 12px;
  }
  .box :global(.bulb) {
    flex: none;
    color: var(--accent);
  }
  .sug {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    border-radius: var(--radius-sm);
    background: var(--panel-2);
    border: var(--border) solid var(--line);
  }
  .sug-head {
    gap: 8px;
  }
  .rules {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .rules code {
    font-family: var(--mono);
    font-size: 12.5px;
  }
  .host {
    width: 150px;
    flex: none;
  }
  .verdict {
    display: flex;
    gap: 10px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--panel-2);
    border-left: 3px solid var(--ok);
    font-size: 12.5px;
  }
  .verdict.ask {
    border-left-color: var(--warn);
  }
  .verdict.deny {
    border-left-color: var(--danger);
  }
  .modes,
  .syntax {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 8px 12px;
    align-items: center;
    font-size: 12.5px;
  }
  .syntax span {
    font-family: var(--font);
    color: var(--text-2);
  }
</style>
