<script lang="ts">
  import { disable, enable, isEnabled } from "@tauri-apps/plugin-autostart";
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { api, errText, type ExportFormat, type OpenIn, type Settings, type SettingsFile } from "../lib/api";
  import { app, attempt, openEthermSettings, toast } from "../lib/state.svelte";
  import { forgetAll } from "../lib/cmdhistory";
  import KeyBinds from "../components/KeyBinds.svelte";
  import { comboOf, matches, prefs, prefsExport, prefsImport, pretty } from "../lib/prefs.svelte";
  import Select from "../components/Select.svelte";
  import Switch from "../components/Switch.svelte";
  import Section from "../components/Section.svelte";
  import DurationInput from "../components/DurationInput.svelte";
  import Seg from "../components/Seg.svelte";
  import Logo from "../components/Logo.svelte";
  import { iconOptions } from "../lib/icons";
  import type { LocalShell } from "../lib/api";
  import { ArrowDownUp, FileInput, FileOutput, FolderInput, FolderOpen, Keyboard, Palette, Play, Power, Shield, ShieldCheck, SlidersHorizontal, SquareTerminal, Volume2, VolumeX } from "@lucide/svelte";
  import { importPick } from "../lib/importer";
  import { INCLUDED, ptToPx, systemFonts, wtFont, type WtFont } from "../lib/termfonts";
  import {
    OPACITY_MAX,
    OPACITY_MIN,
    THEMES,
    applyTheme,
    currentOpacity,
    currentPalette,
    currentScheme,
    currentTheme,
    palettesOf,
    themeExport,
    themeImport,
    type ThemeId,
  } from "../lib/themes";
  import { ETHERM } from "../lib/defaultterm";
  import { SCHEMES, type Scheme } from "../lib/termschemes";

  let theme = $state<ThemeId>(currentTheme());
  let palette = $state(currentPalette(currentTheme()));
  let opacity = $state(currentOpacity(currentTheme()));
  // La muestra de cada tema usa la paleta que tiene elegida.
  const swatchOf = (t: ThemeId) => palettesOf(t).find((p) => p.id === currentPalette(t))?.swatch ?? ["#000", "#000", "#000"];
  const themeName = $derived(THEMES.find((t) => t.id === theme)?.name ?? "");
  const paletteName = $derived(palettesOf(theme).find((p) => p.id === palette)?.name ?? "");
  let scheme = $state(currentScheme());
  const schemeName = $derived(SCHEMES.find((x) => x.id === scheme)?.name ?? "Theme colors");
  let s = $state<Settings>(structuredClone($state.snapshot(app.snap!.settings)));
  let autostart = $state(false);
  // Las shells de esta PC, para elegir el icono de cada una.
  let shells = $state<LocalShell[]>([]);
  api.localShells().then((l) => (shells = l)).catch(() => {});
  const shellIconOpts = iconOptions();
  isEnabled().then((v) => (autostart = v)).catch(() => {});

  let version = $state("");
  api.version().then((v) => (version = v));
  let checking = $state(false);
  let upToDate = $state(false);
  // Cada cuanto busca actualizaciones (config.json, no el vault: hace falta con el vault cerrado).
  let updateEvery = $state(5);
  api.updateEveryGet().then((m) => (updateEvery = m)).catch(() => {});
  async function setUpdateEvery(m: number) {
    // Si no se pudo (fuera de rango), vuelve a mostrar el que quedo.
    if (!(await attempt(() => api.updateEverySet(m)))) updateEvery = await api.updateEveryGet();
  }
  const everyText = (m: number) => (m % 60 === 0 ? `${m / 60} h` : `${m} min`);

  async function checkUpdate() {
    checking = true;
    upToDate = false;
    try {
      upToDate = !(await api.updateCheck());
    } catch (e) {
      attempt(() => Promise.reject(e));
    } finally {
      checking = false;
    }
  }

  let oldPw = $state("");
  let newPw = $state("");

  // Pedir la contrasena al arrancar. Apagarlo pide la contrasena una vez (ver remember.rs).
  let askAtStart = $state(true);
  let startPw = $state("");
  let confirmingStart = $state(false);
  api.startPasswordGet().then((v) => (askAtStart = v)).catch(() => {});

  async function toggleAskAtStart(v: boolean) {
    if (!v) return (confirmingStart = true);
    confirmingStart = false;
    startPw = "";
    if (!(await attempt(() => api.startPasswordSet(true, null), "Ethereon will ask for the password when it starts"))) askAtStart = false;
  }

  async function stopAsking() {
    if (await attempt(() => api.startPasswordSet(false, startPw), "Ethereon will open the vault by itself when it starts")) {
      confirmingStart = false;
      startPw = "";
    }
  }

  function cancelStopAsking() {
    confirmingStart = false;
    startPw = "";
    askAtStart = true;
  }

  // Por defecto el formato propio: lo que se exporta aca se vuelve a importar entero.
  let format = $state<ExportFormat>("json");
  let exportPw = $state("");

  const formats: { id: ExportFormat; label: string; hint: string; secrets: boolean }[] = [
    { id: "json", label: "Ethereon (JSON)", hint: "Everything in plain text: hosts, credentials, groups and host keys. Import it back here or on another PC.", secrets: true },
    { id: "open_ssh", label: "OpenSSH (Termius, VS Code)", hint: "A folder with config and key files. Termius: Import → SSH config.", secrets: true },
    { id: "bitwarden", label: "Bitwarden JSON", hint: "Unencrypted JSON. Bitwarden: Tools → Import data → Bitwarden (json).", secrets: true },
    { id: "csv", label: "CSV (hosts only)", hint: "No secrets. For a spreadsheet.", secrets: false },
  ];
  const fmt = $derived(formats.find((f) => f.id === format)!);

  function pickTheme(t: ThemeId) {
    theme = t;
    palette = currentPalette(t);
    opacity = currentOpacity(t);
    applyTheme(t, palette, opacity);
  }

  function pickPalette(p: string) {
    palette = p;
    applyTheme(theme, p, opacity);
  }

  function pickScheme(id: string) {
    scheme = id;
    applyTheme(theme, palette, opacity, id);
  }

  /** Lo que usa la miniatura de un esquema. "Theme colors" la arma con la muestra de la paleta. */
  function preview(x: Scheme | null) {
    if (x) return `--p-bg:${x.bg};--p-fg:${x.fg};--p-a:${x.ansi[2]};--p-b:${x.ansi[4]};--p-c:${x.ansi[3]};--p-cur:${x.cursor}`;
    const sw = palettesOf(theme).find((p) => p.id === palette)?.swatch ?? swatchOf(theme);
    return `--p-bg:${sw[0]};--p-fg:${sw[2]};--p-a:${sw[2]};--p-b:${sw[1]};--p-c:${sw[2]};--p-cur:${sw[2]}`;
  }

  // Se aplica mientras se arrastra la barra: es solo CSS, y el vidrio de Windows se prende
  // una sola vez al bajar del 100 %.
  function pickOpacity() {
    applyTheme(theme, palette, opacity);
  }

  async function saveSettings() {
    // Los minutos de "Allow inspect for" los cambia la cola de aprobaciones: el valor de aca
    // puede estar viejo.
    const live = app.snap!.settings;
    await attempt(() => api.settingsSave({ ...s, agent_enabled: live.agent_enabled, inspect_window_minutes: live.inspect_window_minutes }), "Settings saved");
  }

  // El volumen se guarda al soltar la barra, sin el boton de Security, y suena para que se
  // escuche como va a quedar. Va con los ajustes guardados, no con lo que se este editando ahi.
  function saveVolume() {
    const v = s.sound_volume;
    api.soundPlay("approval", v).catch(() => {});
    api.settingsSave({ ...app.snap!.settings, sound_volume: v }).catch((e) => toast(String(e), true));
  }

  async function toggleAutostart() {
    await attempt(async () => {
      if (autostart) await disable();
      else await enable();
      autostart = await isEnabled();
    });
  }

  async function changePw() {
    if (newPw.length < 8) return attempt(() => Promise.reject("At least 8 characters"));
    if (await attempt(() => api.changePassword(oldPw, newPw), "Master password changed")) oldPw = newPw = "";
  }

  async function doExport() {
    const ext = format === "csv" ? "csv" : format === "open_ssh" ? "" : "json";
    const path = await save({ defaultPath: format === "open_ssh" ? "ethereon-ssh" : `ethereon-export.${ext}` });
    if (!path) return;
    if (await attempt(() => api.exportData(format, path, fmt.secrets ? exportPw : null).then((m) => m), "Exported")) {
      exportPw = "";
    }
  }

  // ---- fuente de la terminal
  const WT = "__wt__";
  let wt = $state<WtFont | null>(null);
  let installed = $state<string[]>([]);
  wtFont().then((f) => (wt = f));
  systemFonts().then((l) => (installed = l));
  const fontOpts = $derived.by(() => {
    const included = new Set(INCLUDED.map((f) => f.family.replace(/ Variable$/, "")));
    const nerd = (f: string) => /nerd/i.test(f);
    const others = installed.filter((f) => !included.has(f));
    // La elegida puede ser una lista (la de Windows Terminal): se muestra tal cual.
    const cur = prefs.term.fontFamily;
    const listed = !cur || cur === WT || INCLUDED.some((f) => f.family === cur) || installed.includes(cur);
    return [
      { value: "", label: "Theme default" },
      ...(listed ? [] : [{ value: cur, label: cur, hint: "chosen" }]),
      ...(wt ? [{ value: WT, label: "Same as Windows Terminal", hint: `${wt.face} · ${ptToPx(wt.size)} px` }] : []),
      ...INCLUDED.map((f) => ({ value: f.family, label: f.family.replace(/ Variable$/, ""), hint: f.note })),
      ...others.filter(nerd).map((f) => ({ value: f, label: f, hint: "Nerd Font · installed" })),
      ...others.filter((f) => !nerd(f)).map((f) => ({ value: f, label: f, hint: "installed" })),
    ];
  });
  // "Same as Windows Terminal" copia fuente y tamaño; no queda guardado como opcion aparte.
  function pickFont(v: string) {
    if (v === WT && wt) {
      prefs.term.fontFamily = wt.face;
      prefs.term.fontSize = ptToPx(wt.size);
      toast(`Using ${wt.face}, ${ptToPx(wt.size)} px`);
    }
  }

  // ---- atajo global para traer la ventana
  let hotkey = $state<string | null>(null);
  api.hotkeyGet().then((h) => (hotkey = h));
  let recordingHk = $state(false);

  async function setHotkey(combo: string | null) {
    if (await attempt(() => api.hotkeySet(combo), combo ? `Shortcut set: ${pretty(combo)}` : "Shortcut turned off")) hotkey = combo;
  }

  // Donde se abre la carpeta del Explorador: Windows Terminal (con el perfil y el tema de
  // la persona), Etherm o una pestaña de Ethereon.
  let openIn = $state<OpenIn>("wt");
  let wtInstalled = $state(true);
  let ethermInstalled = $state(false);
  api.openInGet().then((o) => ((openIn = o.mode), (wtInstalled = o.wt_installed), (ethermInstalled = o.etherm_installed)));
  async function setOpenIn(m: OpenIn) {
    if (m === "wt" && !wtInstalled) return toast("Windows Terminal is not installed", true);
    if (m === "etherm" && !ethermInstalled) return toast("Etherm is not installed", true);
    if (await attempt(() => api.openInSet(m))) openIn = m;
  }

  // Etherm, la terminal nativa: viene con Ethereon (o instalada sola). Adentro de Ethereon es
  // solo una pestaña; la de las shells locales, si se elige.
  let etherm = $state<{ path: string } | null>(null);
  api.ethermInfo().then((i) => (etherm = i)).catch(() => {});
  const localEngine = $derived(prefs.term.localEngine || (etherm ? "etherm" : "ethereon"));

  // La terminal predeterminada. Si la elegida se desinstalo, vale (y se muestra) Automatic.
  const defTermOpts = $derived([
    { value: "", label: "Automatic" },
    ...(etherm ? [{ value: ETHERM, label: "Etherm", hint: "Native terminal" }] : []),
    ...shells.map((sh) => ({ value: sh.id, label: sh.label, hint: etherm ? "Ethereon's terminal" : undefined })),
  ]);
  const defTerm = $derived(defTermOpts.some((o) => o.value === prefs.term.defaultTerm) ? prefs.term.defaultTerm : "");

  // Graba la combinacion: hace falta Ctrl, Alt o Win, y una letra, numero o F1-F12.
  function onHkKey(e: KeyboardEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") return stopRecordHk();
    const c = comboOf(e);
    if (!c) return;
    const key = c.split("+").pop()!;
    if (!(e.ctrlKey || e.altKey || e.metaKey) || !/^([A-Z0-9]|F([1-9]|1[0-2]))$/.test(key)) {
      toast("Use Ctrl, Alt or Win plus a letter, a number or F1 to F12", true);
      return;
    }
    stopRecordHk();
    setHotkey(c.replace("Win", "Super"));
  }
  function startRecordHk() {
    recordingHk = true;
    prefs.recording = true;
    window.addEventListener("keydown", onHkKey, true);
  }
  function stopRecordHk() {
    recordingHk = false;
    prefs.recording = false;
    window.removeEventListener("keydown", onHkKey, true);
  }

  async function pickStart() {
    const dir = (await open({ directory: true, multiple: false })) as string | null;
    if (dir) {
      prefs.files.customPath = dir;
      prefs.files.localStart = "custom";
    } else if (!prefs.files.customPath) prefs.files.localStart = "desktop";
  }

  async function backup() {
    const path = await save({ defaultPath: "ethereon-vault-backup.json" });
    if (path) attempt(() => api.backup(path), "Encrypted backup saved");
  }

  // ---- solo los ajustes: los del vault, los de config.json y los de la interfaz, sin hosts
  // ni secretos. Importar pide la contrasena (cambia ajustes de seguridad).
  async function exportSettings() {
    const path = await save({ defaultPath: "ethereon-settings.json" });
    if (!path) return;
    const appCfg = { hotkey, open_in: openIn, update_every_mins: updateEvery };
    attempt(() => api.settingsExport(path, appCfg, { prefs: prefsExport(), theme: themeExport() }), "Settings exported");
  }

  let settingsPath = $state<string | null>(null);
  let settingsPw = $state("");
  const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;

  async function pickSettings() {
    const p = (await open({ multiple: false, directory: false })) as string | null;
    if (!p) return;
    settingsPath = p;
    settingsPw = "";
  }

  function cancelSettingsImport() {
    settingsPath = null;
    settingsPw = "";
  }

  async function importSettings() {
    let f: SettingsFile;
    try {
      f = await api.settingsImport(settingsPath!, settingsPw);
    } catch (e) {
      return toast(errText(e), true);
    }
    cancelSettingsImport();
    // Los del vault ya quedaron guardados; aca solo se actualiza lo que muestra la pantalla.
    s = { ...f.vault, agent_enabled: app.snap!.settings.agent_enabled };
    prefsImport(f.ui?.prefs);
    themeImport(f.ui?.theme);
    theme = currentTheme();
    palette = currentPalette(theme);
    opacity = currentOpacity(theme);
    scheme = currentScheme();
    // Los de config.json, con los comandos de siempre: lo que no se puede en esta PC se saltea.
    const a = f.app ?? {};
    const skipped: string[] = [];
    if (a.hotkey !== undefined && a.hotkey !== hotkey) {
      try {
        await api.hotkeySet(a.hotkey);
        hotkey = a.hotkey;
      } catch {
        skipped.push("the global shortcut (something else uses it)");
      }
    }
    if ((a.open_in === "wt" || a.open_in === "etherm" || a.open_in === "tab") && a.open_in !== openIn) {
      if (a.open_in === "wt" && !wtInstalled) skipped.push("opening folders in Windows Terminal (not installed)");
      else if (a.open_in === "etherm" && !ethermInstalled) skipped.push("opening folders in Etherm (not installed)");
      else if (await api.openInSet(a.open_in).then(() => true, () => false)) openIn = a.open_in;
    }
    if (typeof a.update_every_mins === "number" && a.update_every_mins !== updateEvery) {
      if (await api.updateEverySet(a.update_every_mins).then(() => true, () => false)) updateEvery = a.update_every_mins;
    }
    toast(skipped.length ? `Settings imported, except ${skipped.join(" and ")}` : "Settings imported");
  }
</script>

<svelte:window
  onkeydown={(e) => {
    // Ctrl S guarda los ajustes de seguridad (lo demas se guarda solo).
    if (matches(e, "save") && !document.querySelector(".drawer, [role=alertdialog]")) {
      e.preventDefault();
      saveSettings();
    }
  }}
/>

<div class="page">
  <div class="page-head"><h1>Settings</h1></div>

  <div class="sections">
    <Section
      id="appearance"
      title="Appearance"
      icon={Palette}
      summary="{themeName} · {paletteName}{opacity < OPACITY_MAX ? ` · ${opacity}% opacity` : ''}"
    >
      <div class="sub">Theme</div>
      <div class="themes">
        {#each THEMES as t}
          {@const sw = theme === t.id ? (palettesOf(t.id).find((p) => p.id === palette)?.swatch ?? swatchOf(t.id)) : swatchOf(t.id)}
          <button class="theme card" class:on={theme === t.id} onclick={() => pickTheme(t.id)}>
            <div class="sw" style="background: linear-gradient(135deg, {sw[0]} 0 45%, {sw[1]} 45% 75%, {sw[2]} 75%)"></div>
            <span>{t.name}</span>
          </button>
        {/each}
      </div>
      <div class="sub">Palette for {themeName}</div>
      <div class="palettes">
        {#each palettesOf(theme) as p (p.id)}
          <button class="pal" class:on={palette === p.id} onclick={() => pickPalette(p.id)}>
            <span class="dots">
              {#each p.swatch as c}<span style="background: {c}"></span>{/each}
            </span>
            {p.name}
          </button>
        {/each}
      </div>
      <div class="sub">Opacity for {themeName}</div>
      <div class="field">
        <span class="hint">Below 100% the window turns to frosted glass: the desktop shows through, blurred. Each theme remembers its own.</span>
        <div class="vol">
          <input
            type="range"
            min={OPACITY_MIN}
            max={OPACITY_MAX}
            step="5"
            bind:value={opacity}
            oninput={pickOpacity}
            aria-label="Opacity"
          />
          <span class="pct">{opacity}%</span>
        </div>
      </div>
    </Section>

    <Section
      id="security"
      title="Security"
      icon={Shield}
      summary="{s.autolock_minutes ? `Locks after ${s.autolock_minutes} min idle` : 'Never locks by itself'}{askAtStart || confirmingStart ? '' : ' · opens by itself at start'}"
    >
      <div class="grid2">
        <div class="field">Lock after this long without using Ethereon <span class="hint">0 = never. Agent requests do not keep it open.</span>
          <DurationInput label="Lock after" bind:minutes={s.autolock_minutes} />
        </div>
        <label class="field">Approval wait (seconds) <span class="hint">After that the command is rejected</span>
          <input class="num" type="number" min="10" bind:value={s.approval_timeout_secs} />
        </label>
        <div class="field">Keep idle SSH connections
          <DurationInput label="Keep idle SSH connections" min={1} bind:minutes={s.keep_alive_minutes} />
        </div>
        <div class="chk"><Switch bind:checked={s.audit_output}>Save the (masked) output in the audit log, not only its hash</Switch></div>
      </div>
      <div><button class="btn primary" onclick={saveSettings}>Save</button></div>
      <div class="sub">Startup</div>
      <Switch bind:checked={askAtStart} onchange={toggleAskAtStart}>Ask for the master password when Ethereon starts</Switch>
      {#if confirmingStart}
        <label class="field">Master password
          <input type="password" bind:value={startPw} onkeydown={(e) => e.key === "Enter" && startPw && stopAsking()} />
          <span class="hint">Windows keeps the vault key for your user, so the vault opens by itself after a restart. Any program you run, Claude Code included, could use it to open the vault.</span>
        </label>
        <div class="row">
          <button class="btn primary" disabled={!startPw} onclick={stopAsking}>Stop asking</button>
          <button class="btn" onclick={cancelStopAsking}>Cancel</button>
        </div>
      {:else if !askAtStart}
        <div class="faint small">The vault opens by itself when Ethereon starts. Locking it by hand or after the idle time still asks for the password.</div>
      {/if}
      <div class="sub">Master password</div>
      <div class="grid2">
        <input type="password" placeholder="Current password" bind:value={oldPw} />
        <input type="password" placeholder="New password (8+ characters)" bind:value={newPw} />
      </div>
      <div><button class="btn" disabled={!oldPw || !newPw} onclick={changePw}>Change</button></div>
    </Section>

    <Section id="sounds" title="Sounds" icon={Volume2} summary={s.sound_volume ? `Volume ${s.sound_volume}%` : "Muted"}>
      <div class="field">Volume
        <span class="hint">Plays when a command waits for your approval, even with the window in the tray. 0 = muted.</span>
        <div class="vol">
          {#if s.sound_volume}<Volume2 size={15} />{:else}<VolumeX size={15} />{/if}
          <input type="range" min="0" max="100" step="5" bind:value={s.sound_volume} onchange={saveVolume} aria-label="Volume" />
          <span class="pct">{s.sound_volume}%</span>
          <button class="btn" disabled={!s.sound_volume} onclick={() => api.soundPlay("approval", s.sound_volume)}><Play size={13} />Play</button>
        </div>
      </div>
    </Section>

    <Section id="terminal" title="Terminal" icon={SquareTerminal} summary="{schemeName} · copy, paste, font, tab names and icons">
      <div class="sub">Colors</div>
      <div class="schemes" role="radiogroup" aria-label="Terminal colors">
        {#each [null, ...SCHEMES] as x (x?.id ?? "")}
          <button
            class="scheme"
            class:on={scheme === (x?.id ?? "")}
            role="radio"
            aria-checked={scheme === (x?.id ?? "")}
            title={x ? x.name : "The colors of the theme and palette in Appearance"}
            onclick={() => pickScheme(x?.id ?? "")}
          >
            <span class="prev" style={preview(x)}>
              <i class="w"></i>
              <span><i class="a"></i><i class="f"></i></span>
              <span><i class="b"></i><i class="c"></i><i class="cur"></i></span>
            </span>
            <span class="ellipsis">{x ? x.name : "Theme colors"}</span>
          </button>
        {/each}
      </div>
      <div class="term-opts">
        <Switch bind:checked={prefs.term.ctrlCCopy}>Ctrl C copies when there is a selection (otherwise it stops the command)</Switch>
        <Switch bind:checked={prefs.term.ctrlVPaste}>Ctrl V pastes</Switch>
        <Switch bind:checked={prefs.term.rightClick}>Right click copies the selection, or pastes when nothing is selected</Switch>
        <Switch bind:checked={prefs.term.copyOnSelect}>Copy as soon as text is selected</Switch>
        <Switch bind:checked={prefs.term.syntax}>Syntax highlighting in every terminal: IPs, MACs, interfaces, up / down, errors and prompts (network gear, Linux and Windows). Off: turn it on per tab with right click</Switch>
        <Switch bind:checked={prefs.term.suggest}>Gray suggestions while typing in a local shell, from your history and the folders where you are (like Warp). Accept with {pretty(prefs.binds.acceptSuggestion)}; change the key in Keyboard shortcuts or with the label next to the suggestion</Switch>
        <div class="row">
          <span class="muted">Commands typed here are remembered on this PC for the suggestions, except lines that look like they carry a password or token</span>
          <button class="btn sm" onclick={() => (forgetAll(), toast("Remembered commands cleared"))}>Clear</button>
        </div>
        <Switch bind:checked={prefs.term.osc52Copy}>Programs in the terminal can copy to the clipboard (OSC 52: Claude Code, tmux, vim over SSH)</Switch>
        <Switch bind:checked={prefs.term.sixelLikeWt}>Show Sixel images at the size Windows Terminal uses (10×20 pixels per cell)</Switch>
        <Switch bind:checked={prefs.term.ctrlWToShell}>Inside a terminal, Ctrl W goes to the shell (close the tab with Ctrl Shift W)</Switch>
        <Switch bind:checked={prefs.term.shiftEnterNewline}>Shift Enter adds a new line in Claude Code (sends Esc Enter)</Switch>
      </div>
      <div class="grid2">
        <div class="field">Font
          <Select bind:value={prefs.term.fontFamily} options={fontOpts} onchange={pickFont} />
          <span class="hint">Nerd Font icons work with any of them</span>
        </div>
        <div class="field">Font size
          <div class="short">
            <Select
              bind:value={prefs.term.fontSize}
              options={[
                { value: 0, label: "Theme default" },
                ...[12, 13, 14, 15, 16, 18, 20].map((n) => ({ value: n, label: `${n} px` })),
              ]}
            />
          </div>
        </div>
        <label class="field">Tab name follows the folder after (seconds)
          <span class="hint">Local terminals only. 0 = right away, empty = never.</span>
          <input
            class="num"
            type="number"
            min="0"
            placeholder="Never"
            value={prefs.term.folderTitleDelay < 0 ? "" : prefs.term.folderTitleDelay}
            oninput={(e) => {
              const v = e.currentTarget.value.trim();
              prefs.term.folderTitleDelay = v === "" ? -1 : Math.max(0, Math.round(Number(v)) || 0);
            }}
          />
        </label>
        <label class="field">Name change animation (milliseconds)
          <span class="hint">How long the letters spin. 0 = no animation.</span>
          <input
            class="num"
            type="number"
            min="0"
            step="100"
            value={prefs.term.scrambleMs}
            oninput={(e) => (prefs.term.scrambleMs = Math.max(0, Math.round(Number(e.currentTarget.value)) || 0))}
          />
        </label>
      </div>
      {#if shells.length}
        <div class="grid2">
          <div class="field">Default terminal
            <Select value={defTerm} options={defTermOpts} onchange={(v) => (prefs.term.defaultTerm = v)}>
              {#snippet icon(v)}<Logo id={prefs.term.shellIcons[v] ?? "terminal"} size={14} />{/snippet}
            </Select>
            <span class="hint">First in New tab, and the one {prefs.binds.newLocal ? pretty(prefs.binds.newLocal) : "the New local terminal shortcut"} opens{defTerm ? "" : ". Automatic: Etherm is first if it's installed, and the shortcut opens the first shell"}</span>
          </div>
        </div>
        <div class="grid2">
          {#each shells as sh (sh.id)}
            <div class="field">{sh.label} icon
              <Select
                value={prefs.term.shellIcons[sh.id] ?? "terminal"}
                options={shellIconOpts}
                onchange={(v) => (prefs.term.shellIcons = { ...prefs.term.shellIcons, [sh.id]: v })}
              >
                {#snippet icon(v)}<Logo id={v} size={14} />{/snippet}
              </Select>
            </div>
          {/each}
        </div>
      {/if}
    </Section>

    <Section
      id="etherm"
      title="Etherm"
      icon={SquareTerminal}
      summary={etherm ? (localEngine === "etherm" ? "Local terminals open in Etherm" : "Local terminals open in Ethereon") : "Not installed"}
    >
      {#if etherm}
        <div class="grid2">
          <div class="field">Local terminals open in
            <Seg
              value={localEngine}
              options={[
                { value: "ethereon" as const, label: "Ethereon" },
                { value: "etherm" as const, label: "Etherm" },
              ]}
              onchange={(v) => (prefs.term.localEngine = v)}
            />
            <span class="hint">
              {localEngine === "etherm"
                ? `Local tabs opened with ${defTerm ? "" : `${pretty(prefs.binds.newLocal)} or `}the global hotkey are drawn by Etherm, the native terminal. In New tab, the PowerShell, Command Prompt, Git Bash and WSL rows use Ethereon's terminal and the Etherm row opens Etherm.${defTerm ? " The shortcut opens the default terminal (Terminal section)." : ""}`
                : "PowerShell, Command Prompt, Git Bash and WSL tabs use Ethereon's terminal. New tab still has an Etherm row."}
            </span>
          </div>
          <div class="field">Etherm settings
            <div><button class="btn" onclick={() => openEthermSettings()}><SlidersHorizontal size={14} />Open Etherm settings</button></div>
            <span class="hint">Opens in a new tab. Changes apply to the Etherm tabs right away. Ctrl , inside an Etherm tab opens them too.</span>
          </div>
        </div>
        <div class="faint small ellipsis" title={etherm.path}>{etherm.path}</div>
      {:else}
        <div class="faint small">
          Etherm comes with Ethereon's installer, or download it alone from the Releases page on GitHub.
        </div>
      {/if}
    </Section>

    <Section
      id="files"
      title="Files (SFTP)"
      icon={FolderOpen}
      summary="This PC starts in {prefs.files.localStart === 'custom' && prefs.files.customPath ? prefs.files.customPath : prefs.files.localStart === 'home' ? 'your user folder' : 'Desktop'}"
    >
      <div class="grid2">
        <div class="field">This PC starts in
          <Select
            bind:value={prefs.files.localStart}
            options={[
              { value: "desktop", label: "Desktop" },
              { value: "home", label: "User folder" },
              { value: "custom", label: "Another folder", hint: prefs.files.customPath },
            ]}
            onchange={(v) => v === "custom" && !prefs.files.customPath && pickStart()}
          />
        </div>
        {#if prefs.files.localStart === "custom"}
          <div class="field">Folder
            <button class="btn path-btn" onclick={pickStart}>
              <FolderOpen size={14} /><span class="ellipsis">{prefs.files.customPath || "Pick a folder..."}</span>
            </button>
          </div>
        {/if}
      </div>
      <div class="faint small">The left panel of every new SFTP tab opens here. The house button goes back to it.</div>
    </Section>

    <Section id="keys" title="Keyboard shortcuts" icon={Keyboard} summary="Change any shortcut">
      <KeyBinds />
    </Section>

    <Section
      id="app"
      title="Startup and updates"
      icon={Power}
      summary="Ethereon {version} · checks every {everyText(updateEvery)}{autostart ? ' · starts with Windows' : ''}"
    >
      <Switch checked={autostart} onchange={toggleAutostart}>Start with Windows, hidden in the tray</Switch>
      <div class="faint small">Closing the window keeps Ethereon in the tray. Quit from the tray menu.</div>
      <Switch bind:checked={prefs.term.shellOnStart}>Open a local shell when the window opens</Switch>
      <div class="faint small">
        If the window opens with no tabs, it opens one with the default terminal (see Terminal).
      </div>
      <div class="hk">
        <div class="grow">
          <div>Show Ethereon from anywhere</div>
          <div class="faint small">
            Works with the window closed. If a File Explorer folder (or the Desktop) is in front, it opens a terminal in that
            folder.
          </div>
        </div>
        {#if recordingHk}
          <span class="kbd rec">Press the keys...</span>
          <button class="btn" onclick={stopRecordHk}>Cancel</button>
        {:else}
          <span class="kbd" class:off={!hotkey}>{hotkey ? pretty(hotkey) : "Off"}</span>
          <button class="btn" onclick={startRecordHk}>Change</button>
          {#if hotkey}
            <button class="btn" onclick={() => setHotkey(null)}>Turn off</button>
          {:else}
            <button class="btn" onclick={() => setHotkey("Ctrl+Shift+Alt+T")}>Use Ctrl Shift Alt T</button>
          {/if}
        {/if}
      </div>
      {#if hotkey}
        <div class="grid2">
          <div class="field">Open the folder in
            <Seg
              value={openIn}
              options={[
                { value: "wt", label: "Windows Terminal" },
                ...(ethermInstalled ? [{ value: "etherm" as const, label: "Etherm" }] : []),
                { value: "tab", label: "Ethereon" },
              ]}
              onchange={setOpenIn}
            />
            <span class="hint">
              {openIn === "wt"
                ? "With your Windows Terminal profile, theme and font. Ethereon stays in the tray."
                : openIn === "etherm"
                  ? "An Etherm tab in Ethereon."
                  : "A PowerShell 7 tab in Ethereon."}
            </span>
          </div>
        </div>
      {/if}
      <div class="field">Check for updates every
        <DurationInput label="Check for updates every" min={1} bind:minutes={updateEvery} onchange={setUpdateEvery} />
        <span class="hint">Only reads a small file from GitHub. From 1 minute to 7 days.</span>
      </div>
      <div class="row">
        <span class="grow">Ethereon {version}</span>
        {#if app.update?.status === "ready"}
          <button class="btn primary" onclick={() => api.updateNow()}>Install {app.update.version} now</button>
        {:else}
          <button class="btn" onclick={checkUpdate} disabled={checking || !!app.update}>
            {checking ? "Checking..." : app.update ? `Downloading ${app.update.version}...` : "Check for updates"}
          </button>
        {/if}
      </div>
      {#if upToDate}<div class="muted">You have the latest version.</div>{/if}
      <div class="faint small">
        Updates download in the background and install by themselves when the window is closed, the vault is locked and
        no agent command is running. Installing restarts Ethereon, so the vault ends up locked.
      </div>
    </Section>

    <Section id="export" title="Import and export" icon={ArrowDownUp} summary="Ethereon, OpenSSH, Bitwarden, CSV, an encrypted backup or only the settings">
      <div class="sub">Import</div>
      <div class="row">
        <button class="btn primary" onclick={() => importPick()}><FileInput size={14} /> Import a file...</button>
        <button class="btn" onclick={() => importPick(true)}><FolderInput size={14} /> Import a folder...</button>
      </div>
      <div class="faint small">
        The format is detected by itself: Ethereon backups and exports, SSH config (Termius exports too), private
        keys and Bitwarden JSON. It adds to this vault and never replaces what is already here. An encrypted backup
        asks for its own master password.
      </div>
      <div class="sub">Export</div>
      <div class="grid2">
        <div class="field">Format<Select bind:value={format} options={formats.map((f) => ({ value: f.id, label: f.label }))} /></div>
        {#if fmt.secrets}
          <label class="field">Master password
            <input type="password" bind:value={exportPw} />
            <span class="hint">The export has your secrets in plain text</span>
          </label>
        {/if}
      </div>
      <div class="faint small">{fmt.hint}</div>
      <div class="row">
        <button class="btn primary" disabled={fmt.secrets && !exportPw} onclick={doExport}>Export</button>
        <button class="btn" onclick={backup}><ShieldCheck size={14} /> Encrypted backup</button>
      </div>
      <div class="sub">Settings only</div>
      {#if settingsPath}
        <label class="field">Master password
          <input type="password" bind:value={settingsPw} onkeydown={(e) => e.key === "Enter" && settingsPw && importSettings()} />
          <span class="hint">Replaces the settings on this PC with the ones in {baseName(settingsPath)}</span>
        </label>
        <div class="row">
          <button class="btn primary" disabled={!settingsPw} onclick={importSettings}>Import settings</button>
          <button class="btn" onclick={cancelSettingsImport}>Cancel</button>
        </div>
      {:else}
        <div class="row">
          <button class="btn" onclick={exportSettings}><FileOutput size={14} /> Export settings...</button>
          <button class="btn" onclick={pickSettings}><FileInput size={14} /> Import settings...</button>
        </div>
      {/if}
      <div class="faint small">
        Security, sound, appearance, terminal, shortcuts, SFTP and updates. No hosts, credentials or rules. Importing
        replaces these settings on this PC, except the agent switch, and asks for the master password.
      </div>
    </Section>
  </div>

  <div class="faint small foot">Data folder: <code>{app.status?.data_dir}</code></div>
</div>

<style>
  .vol {
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: 460px;
    color: var(--text-2);
  }
  /* La barra de volumen: sin la caja de los demas inputs, con los colores del tema. */
  .vol input[type="range"] {
    flex: 1;
    height: 18px;
    padding: 0;
    border: 0;
    background: transparent;
    appearance: none;
    cursor: pointer;
  }
  .vol input[type="range"]::-webkit-slider-runnable-track {
    height: 4px;
    border-radius: 2px;
    background: var(--line-strong);
  }
  .vol input[type="range"]::-webkit-slider-thumb {
    appearance: none;
    width: 14px;
    height: 14px;
    margin-top: -5px;
    border-radius: 50%;
    background: var(--accent);
    border: 2px solid var(--panel);
    transition: transform 0.12s;
  }
  .vol input[type="range"]:hover::-webkit-slider-thumb {
    transform: scale(1.15);
  }
  .vol input[type="range"]:focus-visible::-webkit-slider-thumb {
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 30%, transparent);
  }
  .pct {
    width: 36px;
    font: 11.5px var(--mono);
    color: var(--text-3);
    text-align: right;
  }
  .themes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 12px;
  }
  .theme {
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    text-align: left;
    font-weight: 600;
  }
  .theme.on {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .palettes {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .pal {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    height: 34px;
    padding: 0 13px 0 8px;
    border-radius: 999px;
    background: var(--panel);
    border: var(--border) solid var(--line);
    font-weight: 550;
    transition: border-color 0.15s;
  }
  .pal:hover {
    border-color: var(--line-strong);
  }
  .pal.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .dots {
    display: inline-flex;
  }
  /* Colores de la terminal: una miniatura de cada esquema, como en Termius. */
  .schemes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 6px;
    max-height: 340px;
    overflow-y: auto;
    padding: 2px;
  }
  .scheme {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
    padding: 6px 10px 6px 6px;
    border-radius: var(--radius-sm);
    border: var(--border) solid transparent;
    font-weight: 550;
    text-align: left;
    color: var(--text-2);
    transition:
      border-color 0.15s,
      background 0.15s;
  }
  .scheme:hover {
    background: var(--hover);
    color: var(--text);
  }
  .scheme.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
    color: var(--text);
  }
  .prev {
    flex: none;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 4px;
    width: 58px;
    height: 38px;
    padding: 0 7px;
    border-radius: 6px;
    background: var(--p-bg);
    border: 1px solid rgba(127, 127, 127, 0.3);
  }
  .prev > span {
    display: flex;
    gap: 3px;
  }
  .prev i {
    display: block;
    height: 4px;
    border-radius: 2px;
  }
  .prev .w {
    background: var(--p-fg);
    opacity: 0.85;
  }
  .prev .a {
    width: 40%;
    background: var(--p-a);
  }
  .prev .f {
    flex: 1;
    background: var(--p-fg);
    opacity: 0.5;
  }
  .prev .b {
    width: 30%;
    background: var(--p-b);
  }
  .prev .c {
    width: 30%;
    background: var(--p-c);
  }
  .prev .cur {
    width: 4px;
    height: 7px;
    margin-top: -1.5px;
    border-radius: 1px;
    background: var(--p-cur);
  }
  .dots span {
    width: 16px;
    height: 16px;
    border-radius: 50%;
    border: 1.5px solid var(--panel);
    margin-left: -5px;
  }
  .dots span:first-child {
    margin-left: 0;
  }
  .sw {
    height: 56px;
    border-radius: var(--radius-sm);
    border: 1px solid rgba(127, 127, 127, 0.25);
  }
  .hk {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding-top: 4px;
  }
  .kbd {
    font-family: var(--mono);
    font-size: 12px;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    border: var(--border) solid var(--line);
    background: var(--panel-2);
    white-space: nowrap;
  }
  .kbd.off {
    color: var(--text-3);
  }
  .kbd.rec {
    border-color: var(--accent);
    color: var(--accent);
  }
  .path-btn {
    justify-content: flex-start;
    min-width: 0;
    height: 36px;
  }
  .sections {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .sub {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.06em;
    margin-bottom: -6px;
  }
  .term-opts {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .chk {
    align-self: end;
    padding-bottom: 8px;
  }
  .small {
    font-size: 12px;
  }
  /* Los campos no ocupan toda la columna: alcanza con lo que entra. */
  .num {
    width: 110px;
  }
  .field > :global(.select-trigger),
  .field > input[type="password"],
  .grid2 > input[type="password"],
  .path-btn {
    max-width: 320px;
  }
  .short {
    width: 170px;
  }
  .foot {
    margin-top: 24px;
  }
</style>
