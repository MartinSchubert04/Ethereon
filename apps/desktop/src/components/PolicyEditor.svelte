<script lang="ts">
  // Editor de reglas de un host o grupo, incluido si el agente puede pasar archivos por
  // SFTP (`files`, apagado por defecto; no aparece en una consola serial).
  //
  // In Approval mode, "Run without asking" (`auto_approve`) lists commands that skip the
  // prompt. With `target` (a saved host or group), Backtest replays the agent's past requests
  // there against the rules being edited (see learn.rs).
  import { api, errText, MODE_LABEL, type Backtest, type LearnTarget, type Mode, type Policy } from "../lib/api";
  import { app } from "../lib/state.svelte";
  import BacktestView from "./BacktestView.svelte";
  import Seg from "./Seg.svelte";
  import Switch from "./Switch.svelte";
  import SizeInput from "./SizeInput.svelte";
  import { ask } from "../lib/confirm.svelte";
  import { pop } from "../lib/motion";

  // `serial`: el host es una consola serial, asi que la lista base de Inspect es la de
  // equipos de red (show, display, get...) y no la de shell.
  let { policy = $bindable(), serial = false, target = null }: { policy: Policy; serial?: boolean; target?: LearnTarget | null } = $props();

  let bt = $state<Backtest | null>(null);
  let btError = $state("");
  let testing = $state(false);
  async function backtest() {
    if (!target) return;
    testing = true;
    btError = "";
    try {
      bt = await api.rulesBacktest(target, $state.snapshot(policy));
    } catch (e) {
      bt = null;
      btError = errText(e);
    }
    testing = false;
  }

  const modes: Mode[] = ["inspect", "approval", "guarded", "unrestricted", "off"];
  const help: Record<Mode, string> = {
    inspect: "Only commands that look without changing anything: reading files and logs, oc/kubectl get, describe, logs and top, exec into a pod with such commands, curl GET, redis-cli info... Never secrets or tokens.",
    approval: "Every command waits until you approve it in Ethereon.",
    guarded: "Anything that is not forbidden runs, without asking. For test machines.",
    unrestricted: "Anything runs, forbidden commands included. Output is still masked and logged. Only for throwaway machines.",
    off: "The agent cannot see or use this host.",
  };

  // Que puede hacer el agente con archivos en cada modo (ver `transfer.rs`).
  const filesHelp: Record<Mode, string> = {
    inspect: "The agent can download text files, with secrets masked. It cannot upload.",
    approval: "Every download and upload waits until you approve it, with the file, direction and size.",
    guarded: "Downloads and uploads run without asking, except forbidden paths (like .ssh).",
    unrestricted: "Downloads and uploads run without asking, forbidden paths included. Downloads are still masked.",
    off: "",
  };

  // Free saca todas las reglas: se confirma antes de elegirlo.
  async function pick(m: Mode) {
    if (m === "unrestricted" && policy.mode !== "unrestricted") {
      const ok = await ask({
        title: "Give the agent total freedom?",
        body: "In Free mode the agent can run anything, including commands on the forbidden list (rm -rf, shutdown, reading ~/.ssh). Output is still masked and every command is logged.",
        confirm: "Use Free",
        danger: true,
      });
      if (!ok) return;
    }
    policy.mode = m;
  }

  const lines = (s: string) =>
    s
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean);
</script>

<div class="stack">
  <Seg value={policy.mode} options={modes.map((m) => ({ value: m, label: MODE_LABEL[m] }))} onchange={pick} />
  <div class="faint">{help[policy.mode]}</div>

  {#if policy.mode === "inspect"}
    <label class="field">
      Only these commands <span class="hint">One rule per line. Empty: Ethereon decides what only looks{serial ? ", with the list for network devices (show, display, get...)" : " (oc, kubectl, curl, redis-cli and exec by what they do; the rest by this list)"}. With rules, only they run.</span>
      <textarea
        class="mono"
        rows="6"
        placeholder={(serial ? app.snap?.default_allow_serial : app.snap?.default_allow)?.join("\n")}
        value={policy.allow.join("\n")}
        oninput={(e) => (policy.allow = lines(e.currentTarget.value))}
      ></textarea>
    </label>
  {/if}

  {#if policy.mode === "approval"}
    <label class="field">
      Run without asking <span class="hint">One rule per line, same syntax as the forbidden list. A command runs on its own when every part matches one of these or only looks. Never with sudo, and never a part that writes through a redirect.</span>
      <textarea
        class="mono"
        rows="3"
        placeholder="systemctl restart nginx"
        value={policy.auto_approve.join("\n")}
        oninput={(e) => (policy.auto_approve = lines(e.currentTarget.value))}
      ></textarea>
    </label>
  {/if}

  {#if policy.mode !== "off"}
    <label class="field">
      Also forbidden here <span class="hint">Added to the global list in Rules.</span>
      <textarea
        class="mono"
        rows="3"
        placeholder="systemctl stop *"
        value={policy.deny.join("\n")}
        oninput={(e) => (policy.deny = lines(e.currentTarget.value))}
      ></textarea>
    </label>
    <div class="grid3">
      <label class="field">Timeout (s)<input type="number" min="1" bind:value={policy.timeout_secs} /></label>
      <label class="field">Max output (KB)<input type="number" min="1" bind:value={policy.max_output_kb} /></label>
      <label class="field">Commands / min<input type="number" min="1" bind:value={policy.max_per_minute} /></label>
    </div>
    <Switch bind:checked={policy.allow_sudo}>Allow sudo (Ethereon types the password)</Switch>
    {#if !serial}
      <Switch bind:checked={policy.files}>Allow file transfer (SFTP)</Switch>
      {#if policy.files}
        <div class="files" transition:pop={{ start: 0.98 }}>
          <div class="faint">
            {filesHelp[policy.mode]} SSH hosts only. Binary files are never downloaded, and nothing that contains a secret
            from the vault is uploaded.
          </div>
          <SizeInput label="Max file size" bind:kb={policy.max_file_kb} />
        </div>
      {/if}
    {/if}
    {#if target}
      <div class="row bt-row">
        <button class="btn sm" disabled={testing} onclick={backtest}>{testing ? "Replaying…" : "Backtest these rules"}</button>
        <span class="faint">Replays the agent's past requests here against these rules, before you save them.</span>
      </div>
      {#if btError}<div class="bad-text">{btError}</div>{/if}
      {#if bt}<BacktestView {bt} />{/if}
    {/if}
  {/if}
</div>

<style>
  .files {
    display: grid;
    grid-template-columns: 1fr 210px;
    gap: 12px;
    align-items: end;
  }
  .bt-row {
    flex-wrap: wrap;
    gap: 6px 10px;
  }
  .bad-text {
    color: var(--danger);
    font-size: 12.5px;
  }
  .grid3 {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 10px;
  }
</style>
