<script lang="ts">
  import { overlay } from "./lib/overlay";
  // Ventana de terminales sacada de la principal: la barra con sus pestañas y las
  // terminales, sin vault. Las pestañas se pueden pasar a otra ventana o volver a la principal.
  // Con el vault bloqueado se tapa igual que la principal (App.svelte): las terminales siguen
  // andando atras, pero no se ven ni se les puede escribir.
  import { app, start } from "./lib/state.svelte";
  import { installShortcuts } from "./lib/shortcuts";
  import { initWindows } from "./lib/windows";
  import { initEtherm } from "./lib/etherm.svelte";
  import { prompt } from "./lib/hostkey.svelte";
  import { confirmState } from "./lib/confirm.svelte";
  import Titlebar from "./components/Titlebar.svelte";
  import TilePane from "./components/TilePane.svelte";
  import SftpPane from "./components/SftpPane.svelte";
  import WorkspacePane from "./components/WorkspacePane.svelte";
  import HostKeyPrompt from "./components/HostKeyPrompt.svelte";
  import Confirm from "./components/Confirm.svelte";
  import Unlock from "./views/Unlock.svelte";
  import { toastIn } from "./lib/motion";
  import { fade } from "svelte/transition";

  app.view = "terminal";
  start();
  installShortcuts();
  initWindows();
  initEtherm();

  const locked = $derived(!!app.status && !app.status.unlocked);
  const on = (k: number) => !locked && app.activeTerm === k;
</script>

<div class="frame">
  <Titlebar {locked} />
  <div class="body">
  <!-- Invisible e inerte, no desmontado: lo que corre en las terminales no se corta (ver App.svelte). -->
  <div class="view" class:hidden={locked} inert={locked}>
    {#each app.terms as t (t.key)}
      <div class="term-wrap" class:shown={app.activeTerm === t.key}>
        {#if t.members && !t.layout}
          <WorkspacePane tab={t} active={on(t.key)} />
        {:else if t.sftp}
          <SftpPane tab={t} active={on(t.key)} />
        {:else}
          <TilePane tab={t} active={on(t.key)} />
        {/if}
      </div>
    {/each}
  </div>
  {#if locked}<div class="cover"><Unlock /></div>{/if}
  </div>
</div>

{#if confirmState.open}<Confirm />{/if}
{#if prompt.error}
  <HostKeyPrompt error={prompt.error} ontrust={() => prompt.resolve?.(true)} oncancel={() => prompt.resolve?.(false)} />
{/if}

<div class="toasts">
  {#each app.toasts as t (t.id)}
    <div class="toast card" class:bad={t.bad} in:toastIn out:fade={{ duration: 150 }} use:overlay>{t.text}</div>
  {/each}
</div>

<style>
  .frame {
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  .body {
    position: relative;
    flex: 1;
    min-height: 0;
  }
  .view {
    position: absolute;
    inset: 0;
  }
  /* Opacidad y no visibility: las terminales se muestran con visibility:visible y le ganarian. */
  .view.hidden {
    opacity: 0;
    pointer-events: none;
  }
  .cover {
    position: absolute;
    inset: 0;
    z-index: 40;
  }
  .term-wrap {
    position: absolute;
    inset: 0;
    visibility: hidden;
  }
  .term-wrap.shown {
    visibility: visible;
  }
  .toasts {
    position: fixed;
    right: 16px;
    bottom: 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 80;
    max-width: 420px;
  }
  .toast {
    padding: 10px 14px;
    background: var(--float, var(--sidebar));
    box-shadow: var(--pop-shadow);
    font-size: 12.5px;
  }
  .toast.bad {
    border-color: var(--danger);
    color: var(--danger);
  }
</style>
