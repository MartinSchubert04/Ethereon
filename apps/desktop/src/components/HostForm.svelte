<script lang="ts">
  import { untrack } from "svelte";
  // El formulario trabaja sobre una copia: se monta de nuevo cada vez que se abre.
  import Drawer from "./Drawer.svelte";
  import PolicyEditor from "./PolicyEditor.svelte";
  import Select from "./Select.svelte";
  import Seg from "./Seg.svelte";
  import Switch from "./Switch.svelte";
  import Logo from "./Logo.svelte";
  import { ICONS, iconOptions, osIcon } from "../lib/icons";
  import { SCHEMES } from "../lib/termschemes";
  import { currentScheme } from "../lib/themes";
  import { RefreshCw, X } from "@lucide/svelte";
  import { flip } from "svelte/animate";
  import { flipMs, pop } from "../lib/motion";
  import { api, DEFAULT_PROMPT, defaultPolicy, defaultSerial, newHost, type Env, type FileProto, type Host, type Parity, type SerialPortInfo, type Transport } from "../lib/api";
  import { app, attempt } from "../lib/state.svelte";
  import { ask } from "../lib/confirm.svelte";

  let { host, onclose }: { host: Host | null; onclose: () => void } = $props();
  const init = untrack(() => host);

  // Copia editable; `original` es el nombre con el que estaba guardado.
  const original = init?.name ?? null;
  let h = $state<Host>(init ? structuredClone($state.snapshot(init)) : newHost());
  // Hosts guardados antes de que existiera el transporte serial.
  h.transport ??= "ssh";
  h.serial ??= defaultSerial();
  let tags = $state(h.tags.join(", "));
  let nameEl = $state<HTMLInputElement>();
  let alts = $state((h.alt_addrs ?? []).join(", "));
  let jump = $state<string[]>([...h.jump]);
  let ownRules = $state(h.policy !== null);
  let policy = $state(h.policy ?? defaultPolicy());
  h.icon ??= null;
  const serial = $derived(h.transport === "serial");
  // "Automatic" dice que se detecto; si todavia no se conecto nunca, que se va a detectar.
  const detected = osIcon(h.os);
  const iconOpts = $derived([
    {
      value: null as string | null,
      label: "Automatic",
      hint: serial ? ICONS.cable.label : detected ? ICONS[detected].label : "detected when you connect",
    },
    ...iconOptions().map((o) => ({ ...o, value: o.value as string | null })),
  ]);
  const autoIcon = $derived(serial ? "cable" : (detected ?? "server"));

  // Colores de la terminal de este host; null = los de Settings → Terminal → Colors.
  h.term_scheme ??= null;
  const general = SCHEMES.find((x) => x.id === currentScheme())?.name ?? "Theme colors";
  const schemeOpts = [
    { value: null as string | null, label: "Same as Settings", hint: general },
    ...SCHEMES.map((x) => ({ value: x.id as string | null, label: x.name, hint: x.light ? "light" : "" })),
  ];
  /** La miniatura de un esquema: el fondo, y el texto y dos colores encima. */
  function swatch(id: string | null | undefined): string {
    const x = SCHEMES.find((s) => s.id === id);
    return x ? `--s-bg:${x.bg};--s-fg:${x.fg};--s-a:${x.ansi[2]};--s-b:${x.ansi[4]}` : "";
  }

  // Protocolo del explorador de archivos (el agente siempre usa SFTP).
  h.file_proto ??= "sftp";
  h.file_port ??= null;
  const fileProtos: { value: FileProto; label: string; hint: string }[] = [
    { value: "sftp", label: "SFTP", hint: "over SSH (default)" },
    { value: "scp", label: "SCP", hint: "over SSH, for servers and devices without SFTP" },
    { value: "ftp", label: "FTP", hint: "not encrypted" },
    { value: "ftps", label: "FTPS", hint: "FTP over TLS" },
  ];
  const isFtp = $derived(h.file_proto === "ftp" || h.file_proto === "ftps");

  const transports: { value: Transport; label: string }[] = [
    { value: "ssh", label: "SSH" },
    { value: "serial", label: "Serial console" },
  ];

  // ---- consola serial: los puertos de esta PC, mas el guardado si ya no esta enchufado.
  let ports = $state<SerialPortInfo[]>([]);
  let scanning = $state(false);
  async function scanPorts() {
    scanning = true;
    ports = await api.serialPorts().catch(() => []);
    scanning = false;
  }
  // Al pasar a Serial (o al abrir un host serial) se buscan los puertos una vez.
  $effect(() => {
    if (serial && !ports.length) scanPorts();
  });
  // Automatico (vacio): el adaptador USB que este enchufado, aunque Windows le cambie el COM.
  // Los que no son un cable de consola (Bluetooth, los de la placa) se pueden elegir a mano,
  // pero el automatico no los prueba.
  const usbNow = $derived(ports.filter((p) => p.console));
  const portOpts = $derived.by(() => {
    const auto = {
      value: "" as string | null,
      label: "Automatic",
      hint: usbNow.length === 1 ? `now ${usbNow[0].name}` : usbNow.length ? `${usbNow.length} USB adapters: the one that answers` : "the USB adapter you plug in",
    };
    const list = ports.map((p) => ({ value: p.name as string | null, label: p.name, hint: [p.label, p.console ? "" : "not used by Automatic"].filter(Boolean).join(" · ") || undefined }));
    if (h.serial.port && !ports.some((p) => p.name === h.serial.port)) list.unshift({ value: h.serial.port, label: h.serial.port, hint: "not plugged in" });
    return [auto, ...list];
  });
  const baudOpts = [1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200].map((b) => ({ value: b, label: String(b) }));
  const dataBitsOpts = [8, 7].map((b) => ({ value: b, label: `${b} data bits` }));
  const parityOpts: { value: Parity; label: string }[] = [
    { value: "none", label: "No parity" },
    { value: "even", label: "Even parity" },
    { value: "odd", label: "Odd parity" },
  ];
  const stopBitsOpts = [1, 2].map((b) => ({ value: b, label: `${b} stop bit${b > 1 ? "s" : ""}` }));

  const loginCreds = $derived(
    (app.snap?.credentials ?? []).filter((c) => (serial ? c.kind === "password" : ["password", "private_key", "certificate"].includes(c.kind))),
  );
  const sudoCreds = $derived((app.snap?.credentials ?? []).filter((c) => c.kind === "sudo_password" || c.kind === "password"));
  const others = $derived((app.snap?.hosts ?? []).filter((x) => x.name !== original && !jump.includes(x.name) && x.transport !== "serial"));
  const envs: { value: Env; label: string }[] = [
    { value: "none", label: "None" },
    { value: "prod", label: "prod" },
    { value: "test", label: "test" },
    { value: "dev", label: "dev" },
  ];
  const groupOpts = $derived([
    { value: null as string | null, label: "No group" },
    ...(app.snap?.groups ?? []).map((g) => ({ value: g.name as string | null, label: g.name, hint: g.policy.mode.replace("_", " ") })),
  ]);
  const credOpts = $derived(
    loginCreds.map((c) => ({ value: c.id, label: c.id, hint: [c.username, c.kind.replace("_", " ")].filter(Boolean).join(" · ") })),
  );
  const sudoOpts = $derived([
    { value: null as string | null, label: "None" },
    ...sudoCreds.map((c) => ({ value: c.id as string | null, label: c.id, hint: c.kind.replace("_", " ") })),
  ]);
  let addJump = $state<string | null>(null);

  // Login: escribir una contraseña aca mismo o usar una credencial del keychain. La
  // contraseña escrita se guarda igual en el vault, como "<host>-password". En una consola
  // serial el login es opcional: muchos equipos no piden nada.
  let login = $state<"none" | "password" | "saved">(init?.credential ? "saved" : init?.transport === "serial" ? "none" : "password");
  let password = $state("");
  const loginOpts = $derived([
    ...(serial ? [{ value: "none" as const, label: "No login" }] : []),
    { value: "password" as const, label: "Password" },
    { value: "saved" as const, label: "Saved credential" },
  ]);
  // Al pasar a consola serial, lo normal es que no pida login: "No login" de entrada (si no
  // se escribio una contraseña ni hay una credencial). Al volver a SSH, que pida contraseña.
  let wasSerial = untrack(() => serial);
  $effect(() => {
    const now = serial;
    untrack(() => {
      if (now === wasSerial) return;
      wasSerial = now;
      if (now && login === "password" && !password) login = "none";
      else if (!now && login === "none") login = "password";
    });
  });
  // Si la credencial elegida trae usuario, el del host puede quedar vacio.
  const credUser = $derived(login === "saved" ? (app.snap?.credentials.find((c) => c.id === h.credential)?.username ?? "") : "");

  // El nombre es lo que usa el agente y el `Host` de ~/.ssh/config: letras, numeros, - _ y .
  // (la misma regla que `valid_name` en commands.rs).
  const NAME_OK = /^[A-Za-z0-9._-]+$/;
  /** Una version valida de un nombre: `192.168.20.14 (unitree)` -> `192.168.20.14-unitree`. */
  const slug = (s: string) =>
    s
      .normalize("NFD")
      .replace(/[\u0300-\u036f]/g, "")
      .replace(/[^A-Za-z0-9._-]+/g, "-")
      .replace(/-+/g, "-")
      .replace(/^-|-$/g, "");
  // Una consola sin nombre se llama "serial-console" (o "-2", "-3"...): no hace falta pensar
  // uno. No lleva el COM: puede cambiar, y el agente no tiene que verlo.
  const defaultName = $derived.by(() => {
    const taken = new Set((app.snap?.hosts ?? []).map((x) => x.name).filter((n) => n !== original));
    let n = "serial-console";
    for (let i = 2; taken.has(n); i++) n = `serial-console-${i}`;
    return n;
  });
  const nameTrim = $derived(h.name.trim());
  const nameBad = $derived(nameTrim !== "" && !NAME_OK.test(nameTrim));
  const nameFix = $derived(nameBad ? slug(nameTrim) : "");

  function newCredId(): string {
    const ids = new Set((app.snap?.credentials ?? []).map((c) => c.id));
    const base = `${slug(h.name.trim()) || "host"}-password`;
    let id = base;
    for (let n = 2; ids.has(id); n++) id = `${base}-${n}`;
    return id;
  }

  const split = (s: string) =>
    s
      .split(",")
      .map((x) => x.trim())
      .filter(Boolean);

  async function save() {
    if (!nameTrim && serial) h.name = defaultName;
    // El error ya se ve debajo del nombre: no mandar nada (ni crear la credencial).
    if (!h.name.trim() || nameBad) {
      nameEl?.focus();
      return;
    }
    let created: string | null = null;
    if (login === "none" && !serial) login = "password";
    if (login === "password") {
      if (!password) return attempt(() => Promise.reject("Type the password, or pick a saved credential"));
      created = newCredId();
      const id = created;
      const ok = await attempt(() =>
        api.credSave({ id, original: null, kind: "password", username: h.user.trim(), secret: password, passphrase: null, certificate: null, note: `Login for ${h.name}` }),
      );
      if (!ok) return;
      h.credential = id;
    } else if (login === "none") {
      h.credential = "";
    }
    const out: Host = {
      ...h,
      port: Number(h.port) || 22,
      serial: { ...h.serial, baud: Number(h.serial.baud) || 9600, timeout_secs: Number(h.serial.timeout_secs) || 20, prompt: h.serial.prompt.trim() || DEFAULT_PROMPT },
      tags: split(tags),
      alt_addrs: serial ? [] : split(alts),
      jump: serial ? [] : [...jump],
      group: h.group || null,
      sudo_credential: serial ? null : h.sudo_credential || null,
      policy: ownRules ? policy : null,
      file_port: isFtp && h.file_port ? Number(h.file_port) || null : null,
    };
    if (await attempt(() => api.hostSave(out, original), "Host saved")) onclose();
    else if (created) {
      // El host no se guardo: no dejar una credencial suelta.
      await api.credDelete(created).catch(() => {});
      h.credential = init?.credential ?? "";
    }
  }

  async function remove() {
    if (original && (await ask({ title: `Delete ${original}?`, body: "Its credentials stay in the keychain.", confirm: "Delete host", danger: true }))) {
      if (await attempt(() => api.hostDelete(original), "Host deleted")) onclose();
    }
  }
</script>

<Drawer title={original ? `Edit ${original}` : "New host"} {onclose} onsave={save}>
  <div class="grid2">
    <div class="field">
      <label for="host-name">Name</label>
      <input id="host-name" bind:this={nameEl} bind:value={h.name} class:bad={nameBad} placeholder={serial ? defaultName : "web-1"} />
      {#if nameBad}
        <span class="hint err">
          Letters, numbers, - _ and . only (no spaces).
          {#if nameFix}<button type="button" class="link" onclick={() => (h.name = nameFix)}>Use {nameFix}</button>{/if}
        </span>
      {:else}
        <span class="hint">{serial && !nameTrim ? `Empty: it is saved as ${defaultName}` : "What the agent calls it. Put the long name in Description"}</span>
      {/if}
    </div>
    <div class="field">Group<Select bind:value={h.group} options={groupOpts} /></div>
  </div>
  <div class="field">Connection
    <Seg bind:value={h.transport} options={transports} />
    <span class="hint">{serial ? "A console cable (switch, router, access point). The agent sends the device's own commands." : "A server over the network, with optional jumps through bastions."}</span>
  </div>

  {#if serial}
    <div class="addr" transition:pop={{ start: 0.98 }}>
      <div class="field">Serial port
        <div class="port-row">
          <Select bind:value={h.serial.port} options={portOpts} />
          <button type="button" class="icon-btn" title="Scan ports again" aria-label="Scan ports again" class:spin={scanning} onclick={scanPorts}><RefreshCw size={14} /></button>
        </div>
        <span class="hint">{h.serial.port ? "If it is not plugged in and there is only one USB adapter, that one is used" : "Uses the USB console cable even if Windows gives it another COM. Bluetooth is skipped"}</span>
      </div>
      <div class="field">Baud rate<Select bind:value={h.serial.baud} options={baudOpts} /></div>
    </div>
    <div class="grid3">
      <div class="field"><Select bind:value={h.serial.data_bits} options={dataBitsOpts} /></div>
      <div class="field"><Select bind:value={h.serial.parity} options={parityOpts} /></div>
      <div class="field"><Select bind:value={h.serial.stop_bits} options={stopBitsOpts} /></div>
    </div>
    <div class="prompt">
      <label class="field">Prompt pattern<input class="mono" bind:value={h.serial.prompt} placeholder={DEFAULT_PROMPT} />
        <span class="hint">Regex for the end of the output: a command is done when the device shows its prompt again</span>
      </label>
      <label class="field">Prompt timeout (s)<input type="number" min="1" bind:value={h.serial.timeout_secs} /><span class="hint">How long to wait for the prompt</span></label>
    </div>
  {:else}
    <div class="addr" transition:pop={{ start: 0.98 }}>
      <label class="field">Hostname or IP<input bind:value={h.hostname} placeholder="10.0.0.5" /></label>
      <label class="field">Port<input type="number" bind:value={h.port} /></label>
    </div>
    <label class="field" transition:pop={{ start: 0.98 }}>Other addresses
      <input bind:value={alts} placeholder="100.64.0.5, nas.tail1234.ts.net:2222" />
      <span class="hint">The same machine elsewhere (LAN, Tailscale). Ethereon tries them all at once and uses the first that answers. Comma separated</span>
    </label>
  {/if}

  <div class="grid2">
    <label class="field">User<input bind:value={h.user} placeholder={credUser ? `${credUser} (from the credential)` : serial ? "admin (if the console asks)" : "deploy"} /></label>
    <div class="field">Login<Seg bind:value={login} options={loginOpts} /></div>
  </div>
  {#if login === "password"}
    <label class="field">Password
      <input type="password" bind:value={password} autocomplete="new-password" placeholder={init?.credential ? "New password for this host" : ""} />
      <span class="hint">Saved encrypted in the vault as {newCredId()}. {serial ? "Typed when the console asks for it." : "Keys and certificates go in Keychain."}</span>
    </label>
  {:else if login === "saved"}
    <div class="field">Credential<Select bind:value={h.credential} options={credOpts} placeholder="Pick one" /></div>
  {:else}
    <div class="field"><span class="hint">The console does not ask for a user or password. Commands from the agent still follow the host's rules.</span></div>
  {/if}
  <div class="grid2">
    {#if serial}
      <div class="field">Enable password<Select bind:value={h.serial.enable_credential} options={sudoOpts} /><span class="hint">Typed after `enable` if the prompt ends in `&gt;`</span></div>
    {:else}
      <div class="field">Sudo password<Select bind:value={h.sudo_credential} options={sudoOpts} /></div>
    {/if}
    <div class="field">Environment<Seg bind:value={h.env} options={envs} /><span class="hint">Only a label: it colors the host and tells the agent it is production</span></div>
  </div>
  <div class="grid2">
    <div class="field">Icon
      <Select bind:value={h.icon} options={iconOpts}>
        {#snippet icon(v)}<Logo id={v ?? autoIcon} size={14} />{/snippet}
      </Select>
    </div>
    <div class="field">Terminal colors
      <Select bind:value={h.term_scheme} options={schemeOpts}>
        {#snippet icon(v)}<span class="swatch" class:general={!v} style={swatch(v)}><i class="f"></i><span><i class="a"></i><i class="b"></i></span></span>{/snippet}
      </Select>
      <span class="hint">Also inside a tiled tab</span>
    </div>
  </div>
  {#if !serial}
    <div class="field">
      Jump through
      <div class="jumps">
        {#each jump as j, i (j)}
          <span class="jchip" animate:flip={{ duration: flipMs() }} transition:pop>
            <span class="n">{i + 1}</span>{j}
            <button type="button" aria-label="Remove {j}" onclick={() => (jump = jump.filter((x) => x !== j))}><X size={12} /></button>
          </span>
        {/each}
        {#if others.length}
          <div class="add">
            <Select
              bind:value={addJump}
              options={others.map((o) => ({ value: o.name as string | null, label: o.name, hint: o.hostname }))}
              placeholder={jump.length ? "Then through..." : "Connect directly"}
              onchange={(v) => {
                if (v) jump = [...jump, v];
                addJump = null;
              }}
            />
          </div>
        {/if}
      </div>
      <span class="hint">Bastions in order. The first one is reached from this PC.</span>
    </div>
  {/if}
  {#if !serial}
    <div class="grid2">
      <div class="field">File transfer
        <Select bind:value={h.file_proto} options={fileProtos} />
        <span class="hint">
          {#if h.file_proto === "ftps"}Uses the host's user and password. The certificate must be trusted by Windows.
          {:else if isFtp}Uses the host's user and password, sent in clear text. Connects directly, without jumps.
          {:else if h.file_proto === "scp"}Lists and edits with ls, mv and rm; transfers with scp.
          {:else}What the files tab uses. The agent always uses SFTP.{/if}
        </span>
      </div>
      {#if isFtp}
        <label class="field" transition:pop={{ start: 0.98 }}>FTP port<input type="number" min="1" max="65535" bind:value={h.file_port} placeholder="21" /></label>
      {/if}
    </div>
  {/if}
  <label class="field">Tags<input bind:value={tags} placeholder={serial ? "cisco, switch" : "nginx, docker"} /><span class="hint">Comma separated</span></label>
  <label class="field">Description
    <textarea bind:value={h.description} rows="3" placeholder={serial ? "Core switch, Cisco IOS. Console cable at the rack." : "Public web server. Nginx in front of the app in Docker."}></textarea>
    <span class="hint">The agent reads this: what the host is for, what runs there</span>
  </label>

  <div class="section-title">Agent rules</div>
  <Switch bind:checked={ownRules}>
    Own rules for this host {#if !ownRules}<span class="faint">(uses the group's, or Approval)</span>{/if}
  </Switch>
  {#if ownRules}<div transition:pop={{ start: 0.98 }}><PolicyEditor bind:policy {serial} target={original ? { host: original } : null} /></div>{/if}

  {#snippet footer()}
    {#if original}<button class="btn danger" onclick={remove}>Delete</button>{/if}
    <span class="grow"></span>
    <button class="btn" onclick={onclose}>Cancel</button>
    <button class="btn primary" onclick={save}>Save</button>
  {/snippet}
</Drawer>

<style>
  input.bad {
    border-color: var(--danger);
  }
  .hint.err {
    color: var(--danger);
  }
  .link {
    margin-left: 4px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  /* La miniatura de un esquema en la lista de colores (la general usa los del tema). */
  .swatch {
    flex: none;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    width: 18px;
    height: 14px;
    padding: 0 3px;
    border-radius: 3px;
    background: var(--s-bg, var(--term-bg));
    border: 1px solid rgba(127, 127, 127, 0.35);
  }
  .swatch span {
    display: flex;
    gap: 1px;
  }
  .swatch i {
    display: block;
    height: 2px;
    border-radius: 1px;
  }
  .swatch .f {
    background: var(--s-fg, var(--term-fg));
  }
  .swatch .a {
    flex: 1;
    background: var(--s-a, var(--accent));
  }
  .swatch .b {
    flex: 1;
    background: var(--s-b, var(--text-3));
  }
  .jumps {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .jchip {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    height: 32px;
    padding: 0 6px 0 6px;
    border-radius: var(--radius-sm);
    background: var(--panel);
    border: var(--border) solid var(--line-strong);
    color: var(--text);
    font-weight: 550;
  }
  .jchip .n {
    display: grid;
    place-items: center;
    min-width: 20px;
    height: 20px;
    border-radius: 5px;
    font-size: 11px;
    background: var(--accent);
    color: var(--accent-ink);
  }
  .jchip button {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 5px;
    color: var(--text-3);
  }
  .jchip button:hover {
    background: var(--hover);
    color: var(--danger);
  }
  .add {
    flex: 1;
    min-width: 180px;
  }
  .addr {
    display: grid;
    grid-template-columns: 1fr 120px;
    gap: 12px;
  }
  .grid3 {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 12px;
  }
  .prompt {
    display: grid;
    grid-template-columns: 1fr 150px;
    gap: 12px;
  }
  .port-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .port-row > :first-child {
    flex: 1;
    min-width: 0;
  }
  .spin :global(svg) {
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
