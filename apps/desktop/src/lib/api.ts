// Tipos y llamadas al backend. Los nombres siguen a los structs de Rust (snake_case).
import { invoke, Channel } from "@tauri-apps/api/core";

export type Env = "none" | "prod" | "test" | "dev";
export type Mode = "inspect" | "approval" | "guarded" | "unrestricted" | "off";
export type CredKind = "password" | "private_key" | "certificate" | "sudo_password" | "api_token";

export interface Policy {
  mode: Mode;
  allow: string[];
  deny: string[];
  timeout_secs: number;
  max_output_kb: number;
  max_per_minute: number;
  allow_sudo: boolean;
  /** El agente puede pasar archivos por SFTP (`download` / `upload`). Solo hosts SSH. */
  files: boolean;
  /** Tamaño máximo de un archivo que pasa el agente, en KB. */
  max_file_kb: number;
  /** Approval mode only: commands that run without asking when every part matches one of
   *  these rules or only looks. Never with sudo. */
  auto_approve: string[];
}

export interface PingStats {
  sent: number;
  received: number;
  /** % perdido (0 a 100). */
  loss: number;
  min_ms: number | null;
  avg_ms: number | null;
  max_ms: number | null;
  jitter_ms: number | null;
  ttl: number | null;
  samples: (number | null)[];
  error: string | null;
}

export interface TcpProbe {
  ok: boolean;
  connect_ms: number | null;
  banner: string | null;
  error: string | null;
}

/** El test de conexion detallado (`host_diagnose`). */
export interface Diagnosis {
  address: string;
  port: number;
  ip: string | null;
  resolve_ms: number | null;
  ping: PingStats;
  tcp: TcpProbe;
  /** Bastiones: lo de arriba es el primero. */
  via: string[];
}

export interface TraceHop {
  ttl: number;
  ip: string | null;
  /** El host del vault con esa IP. */
  host: string | null;
  dns: string | null;
  rtts: (number | null)[];
  last: boolean;
}

export interface Trace {
  host: string;
  address: string;
  ip: string | null;
  hops: TraceHop[];
  reached: boolean;
  via: string[];
  error: string | null;
}

/** Una credencial en claro (`reveal_secret`). */
export interface Revealed {
  username: string;
  secret: string;
  passphrase: string;
  certificate: string;
}

export type Transport = "ssh" | "serial";
export type Parity = "none" | "even" | "odd";

/** Como se habla por el cable de consola (ver `serial.rs`). */
export interface SerialConfig {
  /** `COM3`, `/dev/ttyUSB0`. */
  port: string;
  baud: number;
  data_bits: number;
  parity: Parity;
  stop_bits: number;
  /** Regex que reconoce el prompt del equipo al final de la salida. */
  prompt: string;
  timeout_secs: number;
  /** Credencial con la contraseña de `enable`, si el equipo la pide. */
  enable_credential: string | null;
}

export const DEFAULT_PROMPT = String.raw`[\w\-\.()\[\]/:@~]*[#>$]\s*$`;

export function defaultSerial(): SerialConfig {
  return { port: "", baud: 9600, data_bits: 8, parity: "none", stop_bits: 1, prompt: DEFAULT_PROMPT, timeout_secs: 20, enable_credential: null };
}

export interface SerialPortInfo {
  name: string;
  label: string;
  /** Un adaptador USB-serie: el modo automatico lo usa (Bluetooth y los de la placa no). */
  console: boolean;
}

export interface Host {
  name: string;
  transport: Transport;
  serial: SerialConfig;
  /** Direccion del host SSH (vacia en una consola serial). */
  hostname: string;
  port: number;
  /** Otras direcciones de la misma maquina (LAN, Tailscale): gana la primera que contesta. */
  alt_addrs?: string[];
  user: string;
  credential: string;
  sudo_credential: string | null;
  group: string | null;
  tags: string[];
  env: Env;
  jump: string[];
  description: string;
  policy: Policy | null;
  /** Sistema detectado al conectar ("ubuntu debian"); lo usa el icono. */
  os?: string | null;
  /** Icono elegido a mano (id de lib/icons.ts); si no, el del sistema. */
  icon?: string | null;
  os_rev?: number;
  /** Colores de su terminal (id de lib/termschemes.ts); si no, los de Settings. */
  term_scheme?: string | null;
  /** Protocolo del explorador de archivos (por defecto SFTP). */
  file_proto?: FileProto;
  /** Puerto de FTP / FTPS; null = 21. */
  file_port?: number | null;
}

export type FileProto = "sftp" | "scp" | "ftp" | "ftps";
export const FILE_PROTO_LABEL: Record<FileProto, string> = { sftp: "SFTP", scp: "SCP", ftp: "FTP", ftps: "FTPS" };
/** El nombre del protocolo de archivos de un host ("SFTP" si no eligio otro). */
export const fileProtoOf = (h: Host | undefined | null) => FILE_PROTO_LABEL[h?.file_proto ?? "sftp"];

export interface TftpStatus {
  running: boolean;
  dir: string;
  port: number;
  write: boolean;
  /** Las IPv4 de esta PC. */
  addrs: string[];
}

export type TftpEvent =
  | { kind: "start"; peer: string; file: string; write: boolean; size: number | null }
  | { kind: "done"; peer: string; file: string; write: boolean; bytes: number; ms: number }
  | { kind: "fail"; peer: string; file: string; write: boolean; error: string };

export interface Group {
  name: string;
  policy: Policy;
}

export interface CredView {
  id: string;
  kind: CredKind;
  username: string;
  note: string;
  has_secret: boolean;
  has_passphrase: boolean;
  has_certificate: boolean;
  used_by: string[];
}

export interface KnownHost {
  addr: string;
  fingerprint: string;
  algorithm: string;
}

export interface Device {
  id: string;
  name: string;
  created: string;
  expires: string | null;
  hosts: string[];
  revoked: boolean;
}

export interface Settings {
  agent_enabled: boolean;
  autolock_minutes: number;
  approval_timeout_secs: number;
  audit_output: boolean;
  keep_alive_minutes: number;
  /** 0 a 100; 0 = mudo. */
  sound_volume: number;
  /** Los ultimos minutos elegidos en "Allow inspect for" de una aprobacion. */
  inspect_window_minutes: number;
  /** A command that uses an address or SSH key from a server's output waits for a person. */
  taint_guard: boolean;
  /** Commit confirmed: seconds after which the server reverts a command that can cut access. */
  confirm_revert_secs: number;
}

/** El archivo de "Export settings" (ver export.rs). `app` y `ui` los arma y los lee la interfaz. */
export interface SettingsFile {
  ethereon_settings: number;
  vault: Settings;
  app: { hotkey?: string | null; open_in?: OpenIn; update_every_mins?: number };
  ui: { prefs?: unknown; theme?: unknown };
}

export interface Snapshot {
  hosts: Host[];
  groups: Group[];
  credentials: CredView[];
  known_hosts: KnownHost[];
  devices: Device[];
  denylist: string[];
  settings: Settings;
  default_allow: string[];
  /** La lista base de solo lectura para una consola serial (equipos de red). */
  default_allow_serial: string[];
  default_deny: string[];
}

export interface Status {
  exists: boolean;
  unlocked: boolean;
  agent_enabled: boolean;
  mcp_url: string;
  mcp_error: string | null;
  data_dir: string;
}

export interface Approval {
  id: number;
  host: string;
  env: Env;
  command: string;
  sudo: boolean;
  reason: string;
  device: string;
  warnings: string[];
  created: string;
  /** Un pedido de archivo: qué archivo, en qué dirección y de qué tamaño. */
  file?: FileRequest;
  /** Solo mira (pasa el modo Inspect del host sin sudo, o es una descarga): se puede
   *  aprobar abriendo una ventana de inspeccion. */
  inspect: boolean;
  /** Addresses or SSH keys in the request that first came from a server's output. */
  taint: TaintHit[];
  /** Files the command will change (copied first, so it can be undone). */
  writes: string[];
  /** What it writes that Ethereon can't follow (no undo). */
  untracked: string[];
  /** Why it can cut access: it runs as commit confirmed. */
  lockout: string[];
  /** An upload that replaces a text file: what changes in it (masked unified diff). */
  diff: string | null;
}

/** Something in a request that first came from an output (taint guard). */
export interface TaintHit {
  /** A domain, an IPv4 address, or `ssh key AAAA...`. */
  indicator: string;
  /** The host whose output brought it. */
  host: string;
  /** What produced that output: the command, `download <path>` or `console`. */
  source: string;
  seen: string;
  /** That output read like instructions to an AI. */
  injection: boolean;
}

export type ChangeState = "open" | "reverting" | "reverted" | "undone" | "expired";

export interface ChangedFile {
  path: string;
  before: "file" | "absent" | "big" | "link" | "dir" | "other" | "unreadable";
  /** modified, created, deleted, permissions, unchanged, unknown, not followed, link, other. */
  now: string;
  diff: string;
  added: number;
  removed: number;
}

/** A change an agent command or upload made on an SSH host (see capsule.rs). */
export interface Change {
  id: number;
  host: string;
  command: string;
  device: string;
  sudo: boolean;
  ts: string;
  undo_until: string;
  files: ChangedFile[];
  untracked: string[];
  /** Commit confirmed: why it could cut access. Empty for an ordinary change. */
  lockout: string[];
  state: ChangeState;
  /** While reverting: when the server puts it back. */
  revert_at?: string;
}

export interface UndoResult {
  done: boolean;
  /** Files that changed again since: nothing was undone (force undoes it anyway). */
  changed_since: string[];
  failed: string[];
}

/** Where rules live: a host's own rules or a group's. */
export type LearnTarget = { host: string } | { group: string };
export type LearnKind = "auto_approve" | "deny";

/** A past request, as a backtest lists it. */
export interface Replay {
  ts: string;
  host: string;
  command: string;
  decision: string;
}

/** What a rule change would have done to the agent's past requests (see learn.rs). */
export interface Backtest {
  replayed: number;
  since: string | null;
  /** Approved by a person; would have run on their own. */
  saved: number;
  /** Refused (or unanswered); would have run. */
  let_through: Replay[];
  let_through_total: number;
  /** Ran or approved; a rule would have refused them. */
  blocked: Replay[];
  blocked_total: number;
  /** Refused by a person; a rule refuses them without asking. */
  caught: number;
  /** Ran without asking; would have waited for a person. */
  more_prompts: number;
}

export interface Suggestion {
  target: LearnTarget;
  kind: LearnKind;
  rules: string[];
  examples: string[];
  backtest: Backtest;
}

/** Un host donde lo que solo mira corre sin preguntar hasta `until` (RFC 3339). */
export interface InspectWindow {
  host: string;
  until: string;
}

export interface FileRequest {
  direction: "download" | "upload";
  /** La ruta en el host, como la pidió el agente. */
  path: string;
  size: number;
  /** Subir un archivo de esta PC: cuál. */
  local?: string;
  /** Reemplaza un archivo que ya existe. */
  replaces?: boolean;
}

export type SshError =
  | { kind: "host_key_unknown"; host: string; addr: string; fingerprint: string; algorithm: string }
  | { kind: "host_key_changed"; host: string; addr: string; expected: string; got: string }
  | { kind: "auth"; host: string; user: string; detail: string }
  | { kind: "connect"; host: string; detail: string };

export interface Alert {
  id: number;
  ts: string;
  error: SshError;
}

export interface AuditEntry {
  ts: string;
  device: string;
  client: string;
  host: string;
  command: string;
  sudo: boolean;
  reason: string;
  decision: string;
  detail: string;
  approved_by: string;
  exit_code: number | null;
  duration_ms: number | null;
  output_sha256: string;
  output: string | null;
  masked: number;
  /** Tamaño del archivo en una transferencia del agente (su hash va en output_sha256). */
  bytes?: number;
  /** The agent tool: run, download, upload or console (missing in older lines). */
  tool?: string;
}

export type Decision =
  | { action: "approve" }
  | { action: "reject"; note?: string }
  | { action: "approve_edited"; command: string }
  | { action: "approve_inspect"; minutes: number };

export interface ImportSummary {
  hosts: number;
  credentials: number;
  skipped: number;
  notes: string[];
}

export type ExportFormat = "bitwarden" | "open_ssh" | "csv" | "json";

export interface CredInput {
  id: string;
  original: string | null;
  kind: CredKind;
  username: string;
  secret: string | null;
  passphrase: string | null;
  certificate: string | null;
  note: string;
}

export interface UpdateInfo {
  version: string;
  status: "downloading" | "ready";
}

export interface LocalShell {
  id: string;
  label: string;
}

export interface FileEntry {
  name: string;
  dir: boolean;
  link: boolean;
  size: number;
  mtime: number | null;
  mode: number | null;
}

export type XferEvent =
  | { kind: "progress"; done: number; total: number; file: string }
  | { kind: "done" }
  | { kind: "error"; message: string };

/** La salida de la terminal llega como bytes crudos; los avisos, como objetos. */
/** La salida llega como ArrayBuffer; como lista de numeros si la ventana uso el IPC de respaldo. */
export type TermEvent = ArrayBuffer | number[] | { kind: "exit"; code: number | null } | { kind: "replayed" };

export const api = {
  status: () => invoke<Status>("status"),
  create: (password: string) => invoke<void>("vault_create", { password }),
  unlock: (password: string) => invoke<void>("vault_unlock", { password }),
  lock: () => invoke<void>("vault_lock"),
  changePassword: (old: string, nw: string) => invoke<void>("vault_change_password", { old, new: nw }),
  startPasswordGet: () => invoke<boolean>("start_password_get"),
  startPasswordSet: (ask: boolean, password: string | null) => invoke<void>("start_password_set", { ask, password }),
  touch: () => invoke<void>("touch"),
  snapshot: () => invoke<Snapshot>("snapshot"),
  hostSave: (host: Host, original: string | null) => invoke<void>("host_save", { host, original }),
  hostDelete: (name: string) => invoke<void>("host_delete", { name }),
  hostMove: (name: string, group: string | null, before: string | null) => invoke<void>("host_move", { name, group, before }),
  hostTest: (name: string) => invoke<SshError | null>("host_test", { name }),
  hostDiagnose: (name: string, count?: number) => invoke<Diagnosis>("host_diagnose", { name, count: count ?? null }),
  hostTrace: (name: string) => invoke<Trace>("host_trace", { name }),
  traceAll: () => invoke<Trace[]>("trace_all"),
  /** Los puertos serie de esta PC. */
  serialPorts: () => invoke<SerialPortInfo[]>("serial_ports"),
  openLink: (url: string) => invoke<void>("open_link", { url }),
  hostTrust: (addr: string, fingerprint: string, algorithm: string) =>
    invoke<void>("host_trust", { addr, fingerprint, algorithm }),
  credSave: (cred: CredInput) => invoke<void>("cred_save", { cred }),
  credDelete: (id: string) => invoke<void>("cred_delete", { id }),
  groupSave: (group: Group, original: string | null) => invoke<void>("group_save", { group, original }),
  groupDelete: (name: string) => invoke<void>("group_delete", { name }),
  denylistSave: (rules: string[]) => invoke<void>("denylist_save", { rules }),
  settingsSave: (settings: Settings) => invoke<void>("settings_save", { settings }),
  soundPlay: (name: "approval", volume: number) => invoke<void>("sound_play", { name, volume }),
  agentSet: (on: boolean) => invoke<void>("agent_set", { on }),
  deviceCreate: (name: string, expiresDays: number | null, hosts: string[]) =>
    invoke<{ id: string; token: string; command: string }>("device_create", { name, expiresDays, hosts }),
  deviceRevoke: (id: string) => invoke<void>("device_revoke", { id }),
  deviceDelete: (id: string) => invoke<void>("device_delete", { id }),
  approvals: () => invoke<Approval[]>("approvals_list"),
  resolve: (id: number, decision: Decision) => invoke<void>("approval_resolve", { id, decision }),
  inspectWindows: () => invoke<InspectWindow[]>("inspect_windows_list"),
  changes: () => invoke<Change[]>("changes_list"),
  changeUndo: (id: number, force: boolean) => invoke<UndoResult>("change_undo", { id, force }),
  learnSuggestions: () => invoke<Suggestion[]>("learn_suggestions"),
  rulesBacktest: (target: LearnTarget, policy: Policy) => invoke<Backtest>("rules_backtest", { target, policy }),
  rulesApply: (target: LearnTarget, kind: LearnKind, rules: string[]) => invoke<void>("rules_apply", { target, kind, rules }),
  inspectWindowClose: (host: string) => invoke<void>("inspect_window_close", { host }),
  /** `hosts` vacia: todos los hosts en modo Approval. Devuelve en cuales se abrio. */
  inspectWindowsOpen: (hosts: string[], minutes: number) => invoke<string[]>("inspect_windows_open", { hosts, minutes }),
  alerts: () => invoke<Alert[]>("alerts_list"),
  alertDismiss: (id: number) => invoke<void>("alert_dismiss", { id }),
  policyTest: (host: string, command: string) =>
    invoke<{ verdict: "allow" | "ask" | "deny"; detail: string }>("policy_test", { host, command }),
  auditSearch: (query: string, limit?: number) => invoke<AuditEntry[]>("audit_search", { query, limit }),
  auditVerify: () => invoke<string>("audit_verify"),
  auditExport: (path: string) => invoke<number>("audit_export", { path }),
  importSshConfig: (path: string | null) => invoke<ImportSummary>("import_ssh_config", { path }),
  importKeyFile: (path: string) => invoke<ImportSummary>("import_key_file", { path }),
  importBitwarden: (path: string) => invoke<ImportSummary>("import_bitwarden", { path }),
  /** Una credencial en claro. Sin `password` solo funciona si se dio hace poco. */
  revealSecret: (id: string, password: string | null) => invoke<Revealed>("reveal_secret", { id, password }),
  revealUnlocked: () => invoke<boolean>("reveal_unlocked"),
  exportData: (format: ExportFormat, path: string, password: string | null) =>
    invoke<string>("export_data", { format, path, password }),
  backup: (path: string) => invoke<void>("backup_vault", { path }),
  settingsExport: (path: string, app: SettingsFile["app"], ui: SettingsFile["ui"]) =>
    invoke<void>("settings_export", { path, app, ui }),
  /** Reemplaza los ajustes del vault y devuelve el archivo, para aplicar `app` y `ui`. */
  settingsImport: (path: string, password: string) => invoke<SettingsFile>("settings_import", { path, password }),
  version: () => invoke<string>("app_version"),
  updateStatus: () => invoke<UpdateInfo | null>("update_status"),
  updateCheck: () => invoke<string | null>("update_check"),
  updateNow: () => invoke<void>("update_now"),
  updateEveryGet: () => invoke<number>("update_every_get"),
  updateEverySet: (minutes: number) => invoke<void>("update_every_set", { minutes }),
  termOpen: (host: string, cols: number, rows: number, onEvent: Channel<TermEvent>) =>
    invoke<number>("term_open", { host, cols, rows, onEvent }),
  termWrite: (id: number, data: string) => invoke<void>("term_write", { id, data }),
  /** La tecla Break de PuTTY, en una consola serial. */
  termBreak: (id: number) => invoke<void>("term_break", { id }),
  /** Guarda la imagen del portapapeles como PNG temporal y devuelve su ruta (shells locales). */
  termPasteImageLocal: () => invoke<string | null>("term_paste_image_local"),
  /** Si el portapapeles tiene una imagen (sin leerla entera hacia la interfaz). */
  clipboardHasImage: () => invoke<boolean>("clipboard_has_image"),
  /** El historial de la propia shell local (PSReadLine, .bash_history), mas nuevo al final. */
  shellHistory: (shell: string) => invoke<string[]>("shell_history", { shell }),
  termResize: (id: number, cols: number, rows: number) => invoke<void>("term_resize", { id, cols, rows }),
  termClose: (id: number) => invoke<void>("term_close", { id }),
  /** Sube la imagen del portapapeles al host y devuelve su ruta (null si no hay imagen). */
  termPasteImage: (host: string) => invoke<string | null>("term_paste_image", { host }),
  /** Sube archivos de esta PC al host y devuelve sus rutas alli. */
  termPasteFiles: (host: string, paths: string[]) => invoke<string[]>("term_paste_files", { host, paths }),
  /** Suelta la sesion para que otra ventana la tome. */
  termDetach: (id: number) => invoke<void>("term_detach", { id }),
  /** Toma una sesion que solto otra ventana (recibe primero lo ultimo que se vio). */
  termAttach: (id: number, onEvent: Channel<TermEvent>) => invoke<void>("term_attach", { id, onEvent }),
  sftpOpen: (host: string) => invoke<{ id: number; home: string; proto: string }>("sftp_open", { host }),
  tftpStart: (dir: string, port: number, write: boolean) => invoke<TftpStatus>("tftp_start", { dir, port, write }),
  tftpStop: () => invoke<TftpStatus>("tftp_stop"),
  tftpStatus: () => invoke<TftpStatus>("tftp_status"),
  sftpClose: (id: number) => invoke<void>("sftp_close", { id }),
  sftpList: (id: number, path: string) => invoke<FileEntry[]>("sftp_list", { id, path }),
  sftpRealpath: (id: number, path: string) => invoke<string>("sftp_realpath", { id, path }),
  sftpMkdir: (id: number, path: string) => invoke<void>("sftp_mkdir", { id, path }),
  sftpRename: (id: number, from: string, to: string) => invoke<void>("sftp_rename", { id, from, to }),
  sftpRemove: (id: number, paths: string[]) => invoke<void>("sftp_remove", { id, paths }),
  /** Cada lado es una sesion SFTP (su id) o esta PC (null). */
  filesTransfer: (from: number | null, to: number | null, paths: string[], into: string, onEvent: Channel<XferEvent>) =>
    invoke<number>("files_transfer", { from, to, paths, into, onEvent }),
  sftpCancel: (transfer: number) => invoke<void>("sftp_cancel", { transfer }),
  localHome: () => invoke<string>("local_home"),
  localList: (path: string) => invoke<FileEntry[]>("local_list", { path }),
  localMkdir: (path: string) => invoke<void>("local_mkdir", { path }),
  localRename: (from: string, to: string) => invoke<void>("local_rename", { from, to }),
  localRemove: (paths: string[]) => invoke<void>("local_remove", { paths }),
  importDetect: (path: string) =>
    invoke<{ kind: string; label: string; needs_password: boolean }>("import_detect", { path }),
  importAuto: (path: string, password: string | null) => invoke<ImportSummary>("import_auto", { path, password }),
  localShells: () => invoke<LocalShell[]>("local_shells"),
  termOpenLocal: (shell: string, cols: number, rows: number, cwd: string | null, onEvent: Channel<TermEvent>) =>
    invoke<number>("term_open_local", { shell, cols, rows, cwd, onEvent }),
  takeOpenHere: () => invoke<{ cwd: string; reuse: boolean; engine: "etherm" | null } | null>("take_open_here"),
  hotkeyGet: () => invoke<string | null>("hotkey_get"),
  hotkeySet: (combo: string | null) => invoke<void>("hotkey_set", { combo }),
  /** Vidrio de Windows detras de todas las ventanas (cuando la opacidad baja del 100 %). */
  windowGlass: (on: boolean) => invoke<void>("window_glass", { on }),
  openInGet: () => invoke<{ mode: OpenIn; wt_installed: boolean; etherm_installed: boolean }>("open_in_get"),
  openInSet: (mode: OpenIn) => invoke<void>("open_in_set", { mode }),
  /** Etherm, la terminal nativa: null si no esta (ni al lado de Ethereon ni instalada sola). */
  ethermInfo: () => invoke<{ path: string } | null>("etherm_info"),
  // Paneles de Etherm adentro de Ethereon (ver src-tauri/src/etherm.rs y lib/etherm.svelte.ts).
  // Los rectangulos son [x, y, ancho, alto] en pixeles fisicos de esta ventana.
  ethermHostStart: () => invoke<void>("etherm_host_start"),
  /** La pagina de esta ventana empieza: cierra los paneles que tenia (si se recargo). */
  ethermWindowReset: () => invoke<void>("etherm_window_reset"),
  /** `settings`: el panel muestra los settings de Etherm en vez de una shell. */
  ethermPaneOpen: (shell: string | null, cwd: string | null, rect: EthermRect, visible: boolean, focus: boolean, settings = false) =>
    invoke<number>("etherm_pane_open", { shell, cwd, rect, visible, focus, settings }),
  ethermPaneAttach: (id: number, rect: EthermRect, visible: boolean) => invoke<void>("etherm_pane_attach", { id, rect, visible }),
  ethermPaneHandoff: (ids: number[], label: string) => invoke<void>("etherm_pane_handoff", { ids, label }),
  ethermPaneBounds: (id: number, rect: EthermRect) => invoke<void>("etherm_pane_bounds", { id, rect }),
  ethermPaneVisible: (id: number, visible: boolean) => invoke<void>("etherm_pane_visible", { id, visible }),
  ethermPaneHoles: (id: number, rects: EthermRect[]) => invoke<void>("etherm_pane_holes", { id, rects }),
  ethermPaneFocus: (id: number) => invoke<void>("etherm_pane_focus", { id }),
  ethermPaneBlur: () => invoke<void>("etherm_pane_blur"),
  ethermWebviewFocus: () => invoke<void>("etherm_webview_focus"),
  ethermPaneInput: (id: number, text: string) => invoke<void>("etherm_pane_input", { id, text }),
  ethermPaneClose: (id: number) => invoke<void>("etherm_pane_close", { id }),
  ethermKeys: (chords: string[]) => invoke<void>("etherm_keys", { chords }),
  /** Paneles que siguieron andando mientras Ethereon se actualizaba y que ninguna ventana tomo. */
  ethermAdopted: () => invoke<EthermAlive[]>("etherm_adopted"),
};

export type EthermRect = [number, number, number, number];

/** Un panel de Etherm que siguio andando durante la actualizacion. */
export interface EthermAlive {
  id: number;
  cwd?: string | null;
  title?: string | null;
  exited?: number | null;
}

/** Lo que avisa Etherm (evento "etherm-embed"). "gone": el proceso termino; se perdieron sus
 *  paneles (`ids`; sin `ids`, los que van hasta `last`). */
export type EthermEvent =
  | { ev: "hello"; version: string }
  | { ev: "ready"; id: number }
  | { ev: "title"; id: number; title: string }
  | { ev: "cwd"; id: number; path: string }
  | { ev: "focus"; id: number }
  | { ev: "key"; id: number; chord: string }
  | { ev: "bell"; id: number }
  | { ev: "exit"; id: number; code: number | null }
  | { ev: "error"; id?: number | null; message: string }
  | { ev: "gone"; last: number; ids?: number[] };

/** Donde abre la carpeta el atajo global: Windows Terminal, Etherm o una pestaña de Ethereon. */
export type OpenIn = "wt" | "etherm" | "tab";

export function defaultPolicy(): Policy {
  return { mode: "approval", allow: [], deny: [], timeout_secs: 60, max_output_kb: 256, max_per_minute: 30, allow_sudo: true, files: false, max_file_kb: 1024, auto_approve: [] };
}

export function newHost(): Host {
  return {
    name: "",
    transport: "ssh",
    serial: defaultSerial(),
    hostname: "",
    port: 22,
    user: "",
    credential: "",
    sudo_credential: null,
    group: null,
    tags: [],
    env: "none",
    jump: [],
    description: "",
    policy: null,
  };
}

export const MODE_LABEL: Record<Mode, string> = {
  inspect: "Inspect",
  approval: "Approval",
  guarded: "Guarded",
  unrestricted: "Free",
  off: "No agent",
};

export const KIND_LABEL: Record<CredKind, string> = {
  password: "Password",
  private_key: "Private key",
  certificate: "Key + certificate",
  sudo_password: "Sudo password",
  api_token: "API token",
};

export function errText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}

/** El usuario con el que se entra: el del host, o si esta vacio el de su credencial. */
export function userOf(h: Host, creds: CredView[] | undefined): string {
  return h.user || creds?.find((c) => c.id === h.credential)?.username || "";
}

/** `8N1`, `7E1`: bits de datos, paridad y de parada. */
export function framing(s: SerialConfig): string {
  return `${s.data_bits}${s.parity[0].toUpperCase()}${s.stop_bits}`;
}

/** La linea debajo del nombre de un host: `user@host:puerto`, o `COM3 · 9600 8N1` en serial. */
export function addrOf(h: Host, creds: CredView[] | undefined): string {
  if (h.transport === "serial") return `${h.serial.port || "USB (automatic)"} · ${h.serial.baud} ${framing(h.serial)}`;
  const user = userOf(h, creds);
  return `${user ? `${user}@` : ""}${h.hostname}${h.port !== 22 ? `:${h.port}` : ""}`;
}
