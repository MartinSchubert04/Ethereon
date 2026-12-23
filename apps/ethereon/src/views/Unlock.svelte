<script lang="ts">
  import { LoaderCircle, Lock } from "@lucide/svelte";
  import { api, errText } from "../lib/api";
  import { app, refresh } from "../lib/state.svelte";
  import Select from "../components/Select.svelte";

  // Con el vault roto o borrado y copias de otros dias, se ofrece volver a una.
  let days = $state<string[]>([]);
  let day = $state("");
  let damaged = $state(false);
  let fresh = $state(false);
  const missing = $derived(!app.status?.exists);
  const restoring = $derived(days.length > 0 && (damaged || missing) && !fresh);
  const creating = $derived(missing && !restoring);

  const dayName = (d: string) => new Date(`${d}T12:00`).toLocaleDateString([], { weekday: "short", year: "numeric", month: "short", day: "numeric" });

  async function look() {
    const c = await api.vaultCopies();
    damaged = c.damaged;
    days = c.days;
    if (!days.includes(day)) day = days[0] ?? "";
  }
  $effect(() => {
    void missing;
    look().catch(() => {});
  });
  let password = $state("");
  let confirm = $state("");
  let error = $state("");
  let busy = $state(false);
  let shake = $state(false);

  async function submit(e: Event) {
    e.preventDefault();
    error = "";
    if (creating && password !== confirm) {
      error = "The passwords do not match.";
      return;
    }
    busy = true;
    try {
      await (restoring ? api.vaultRestoreCopy(day, password) : creating ? api.create(password) : api.unlock(password));
      password = confirm = "";
      await refresh();
    } catch (err) {
      error = errText(err);
      // Si el archivo se rompio recien ahora, aparecen las copias.
      if (!restoring) await look().catch(() => {});
      // Contraseña incorrecta: la tarjeta tiembla, como en macOS.
      shake = false;
      requestAnimationFrame(() => (shake = true));
    } finally {
      busy = false;
    }
  }
</script>

<div class="wrap">
  <!-- El temblor va en un envoltorio propio: puesto en la tarjeta reemplazaba su animacion de
       entrada (.stagger), y al sacarlo el navegador la repetia desde opacidad 0: la ventana
       parecia pestañear. -->
  <div class="shaker" class:shake onanimationend={(e) => e.animationName === "shake" && (shake = false)}>
  <form class="card box stagger" onsubmit={submit}>
    <div class="logo titlebar"><span><Lock size={20} /></span></div>
    <h1>{restoring ? "Restore your vault" : creating ? "Create your vault" : "Ethereon is locked"}</h1>
    <p class="muted">
      {#if restoring}
        The vault file is {damaged ? "damaged" : "missing"}. Pick a daily copy and enter the master password. Each one is the vault before that day's
        first change, so later changes are lost, and agents you revoked or rules you tightened since then come back.
      {:else if creating}
        Your hosts, keys and rules are encrypted with this password. Nobody can recover it, so keep it somewhere safe.
      {:else}
        Enter the master password. While it is locked, agents get no access.
      {/if}
    </p>
    {#if restoring}
      <Select bind:value={day} options={days.map((d) => ({ value: d, label: dayName(d) }))} />
    {/if}
    <!-- svelte-ignore a11y_autofocus -->
    <input type="password" placeholder="Master password" bind:value={password} autofocus />
    {#if creating}
      <input type="password" placeholder="Repeat it" bind:value={confirm} />
    {/if}
    {#if error}<div class="err">{error}</div>{/if}
    <button class="btn primary big" disabled={busy || password.length < (creating ? 8 : 1)}>
      {#if busy}<LoaderCircle size={15} class="spin" />{/if}
      {restoring ? "Restore and unlock" : creating ? "Create vault" : "Unlock"}
    </button>
    {#if restoring && missing}
      <button type="button" class="btn ghost" onclick={() => (fresh = true)}>Create a new vault</button>
    {/if}
    {#if creating}<div class="faint small">At least 8 characters.</div>{/if}
  </form>
  </div>
</div>

<style>
  .wrap {
    height: 100%;
    display: grid;
    place-items: center;
    padding: 20px;
  }
  .shaker {
    width: min(380px, 100%);
  }
  .box {
    width: 100%;
    padding: 28px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    box-shadow: var(--pop-shadow);
  }
  .logo {
    display: grid;
    place-items: center;
    height: 46px;
    border-radius: var(--radius-sm);
    margin-bottom: 4px;
  }
  .logo span {
    display: grid;
    place-items: center;
    width: 46px;
    height: 46px;
    border-radius: 12px;
    background: var(--primary-bg);
    color: var(--accent-ink);
    border: var(--border) solid var(--line);
  }
  h1 {
    margin: 0;
    font-size: 19px;
    text-align: center;
  }
  p {
    margin: 0 0 6px;
    text-align: center;
    font-size: 12.5px;
    line-height: 1.5;
  }
  .big {
    height: 38px;
  }
  .err {
    color: var(--danger);
    font-size: 12.5px;
  }
  .small {
    font-size: 11.5px;
    text-align: center;
  }
</style>
