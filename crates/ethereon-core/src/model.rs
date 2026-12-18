//! Lo que se guarda dentro del vault. Todo vive cifrado en un solo archivo: hosts, reglas y
//! huellas tambien, para que un proceso de la misma PC (el agente, por ejemplo) no pueda
//! editarlos sin la contrasena maestra.

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VaultData {
    #[serde(default)]
    pub credentials: Vec<Credential>,
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Huellas confirmadas: "hostname:puerto" -> "SHA256:..."
    #[serde(default)]
    pub known_hosts: Vec<KnownHost>,
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default)]
    pub denylist: Vec<String>,
    /// Clave del HMAC que encadena la auditoria (para notar si alguien la edita).
    #[serde(default)]
    pub audit_key: String,
    #[serde(default)]
    pub settings: Settings,
    /// Como estaban las ventanas y pestañas antes de una actualizacion, con el texto que
    /// tenia cada terminal (puede tener secretos: por eso va aca y no en un archivo). Lo
    /// guarda la interfaz al actualizar y lo usa una sola vez, al desbloquear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_session: Option<serde_json::Value>,
}

/// Ajustes que afectan la seguridad: viven en el vault para que el agente no pueda
/// cambiarlos editando un archivo.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Interruptor general del acceso del agente.
    pub agent_enabled: bool,
    /// Minutos sin uso de la interfaz hasta bloquear el vault (0 = nunca).
    pub autolock_minutes: u64,
    /// Cuanto espera un comando a que lo apruebes antes de rechazarse solo.
    pub approval_timeout_secs: u64,
    /// Guardar la salida (enmascarada) en la auditoria, ademas del hash.
    pub audit_output: bool,
    /// Minutos que una conexion SSH sin uso queda abierta para el proximo comando.
    pub keep_alive_minutes: u64,
    /// Volumen de los sonidos (el de un pedido de aprobacion), de 0 a 100; 0 = mudo. Aca y
    /// no en la interfaz: si el agente pudiera silenciarlo, un pedido pasaria sin que lo oigas.
    pub sound_volume: u8,
    /// Los ultimos minutos que se eligieron en "Allow inspect for" de una aprobacion (dejar
    /// pasar lo que solo mira en un host por un rato). Se recuerda para la proxima.
    #[serde(alias = "read_window_minutes")]
    pub inspect_window_minutes: u32,
    /// Taint guard (see `taint.rs`): a command that uses an address or an SSH key that first
    /// showed up in a server's output waits for a person, whatever the host's mode (Free
    /// excepted). Here and not in the UI: the agent must not be able to switch it off.
    pub taint_guard: bool,
    /// Commit confirmed (see `capsule.rs`): seconds after which the server reverts a command
    /// that can cut access (firewall, network, sshd config) unless Ethereon logs in again.
    pub confirm_revert_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            agent_enabled: true,
            autolock_minutes: 30,
            approval_timeout_secs: 300,
            audit_output: false,
            keep_alive_minutes: 5,
            sound_volume: 70,
            inspect_window_minutes: 15,
            taint_guard: true,
            confirm_revert_secs: 120,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Credential {
    /// El ID que ven los hosts y el agente, por ejemplo `bastion-key`.
    pub id: String,
    #[zeroize(skip)]
    pub kind: CredentialKind,
    /// Usuario de login (opcional). Lo usan los hosts que dejan su usuario vacio.
    #[serde(default)]
    pub username: String,
    /// Contrasena, clave privada (PEM/OpenSSH), contrasena de sudo o token.
    pub secret: String,
    /// Passphrase de la clave privada, si tiene.
    #[serde(default)]
    pub passphrase: String,
    /// Certificado SSH (`ssh-ed25519-cert-v01@openssh.com ...`), si la clave lo usa.
    #[serde(default)]
    pub certificate: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    Password,
    PrivateKey,
    Certificate,
    SudoPassword,
    ApiToken,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Env {
    /// Sin ambiente: el host no se marca. Es lo que tienen los hosts nuevos.
    #[default]
    #[serde(rename = "none")]
    Unset,
    Prod,
    Test,
    Dev,
}

impl Env {
    pub fn as_str(self) -> &'static str {
        match self {
            Env::Unset => "",
            Env::Prod => "prod",
            Env::Test => "test",
            Env::Dev => "dev",
        }
    }
}

/// Por donde viaja un comando. Los vaults de antes no tienen el campo: se leen como SSH.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    #[default]
    Ssh,
    /// Cable de consola (switches, APs, routers). Ver `serial.rs`.
    Serial,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

/// Como se habla por el cable de consola. Los defaults son 9600 8N1, lo que traen casi
/// todos los equipos de red.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialConfig {
    /// `COM3`, `/dev/ttyUSB0`. Para el agente es como la IP: nunca sale por el MCP. Vacio =
    /// automatico: el adaptador USB-serie que este enchufado (ver `serial::open`).
    pub port: String,
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    /// Expresion regular que reconoce el prompt del equipo al final de la salida. En serial
    /// no hay codigo de salida: el comando termino cuando vuelve el prompt.
    pub prompt: String,
    /// Cuanto espera el prompt despues de mandar un comando (segundos).
    pub timeout_secs: u64,
    /// ID de la contrasena de `enable` (modo privilegiado), si el equipo la pide.
    pub enable_credential: Option<String>,
}

impl Default for SerialConfig {
    fn default() -> Self {
        SerialConfig {
            port: String::new(),
            baud: 9600,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            prompt: DEFAULT_PROMPT.into(),
            timeout_secs: 20,
            enable_credential: None,
        }
    }
}

/// `Switch#`, `Router>`, `user@host:~$`, `[edit] user@fw#`, `AP(config)#`.
pub const DEFAULT_PROMPT: &str = r"[\w\-\.()\[\]/:@~]*[#>$]\s*$";

/// Por donde pasa archivos el explorador de un host (el agente siempre usa SFTP).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileProto {
    #[default]
    Sftp,
    /// Por la conexion SSH, para servidores sin SFTP y equipos de red.
    Scp,
    /// Con el usuario y la contrasena del host, directo (sin bastiones).
    Ftp,
    /// FTP con `AUTH TLS`; el certificado tiene que ser de confianza para Windows.
    Ftps,
}

impl FileProto {
    pub fn is_default(&self) -> bool {
        *self == FileProto::Sftp
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Host {
    /// Nombre unico; es lo que usa el agente en `run(host, ...)`.
    pub name: String,
    #[serde(default)]
    pub transport: Transport,
    /// Solo con `transport == Serial`; los hosts SSH lo llevan en blanco.
    #[serde(default)]
    pub serial: SerialConfig,
    /// Direccion del host SSH (vacia en uno serial).
    #[serde(default)]
    pub hostname: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Otras direcciones de la misma maquina (la IP de la LAN y la de Tailscale, por ejemplo):
    /// `host` o `host:puerto`, sin puerto usa `port`. Al conectar se prueban todas a la vez
    /// junto con `hostname` y se queda la primera que contesta (ver `ssh::connect`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alt_addrs: Vec<String>,
    /// Usuario de login. En un host serial puede quedar vacio si la consola no pide login.
    #[serde(default)]
    pub user: String,
    /// ID de la credencial de login.
    #[serde(default)]
    pub credential: String,
    /// ID de la contrasena de sudo (opcional).
    #[serde(default)]
    pub sudo_credential: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub env: Env,
    /// Saltos en orden: el primero es al que se conecta la PC.
    #[serde(default)]
    pub jump: Vec<String>,
    /// Contexto para el agente: para que es, que corre.
    #[serde(default)]
    pub description: String,
    /// Reglas propias; si es None usa las del grupo.
    #[serde(default)]
    pub policy: Option<Policy>,
    /// Que sistema corre ("ubuntu debian", "freebsd"...), para el icono. Lo detecta la
    /// terminal la primera vez que se conecta (ver `Broker::detect_os`).
    #[serde(default)]
    pub os: Option<String>,
    /// Con que version de la deteccion se pregunto (ver `ssh::OS_PROBE_REV`); 0 = nunca.
    #[serde(default)]
    pub os_rev: u32,
    /// Icono elegido a mano; si es None se usa el del sistema detectado.
    #[serde(default)]
    pub icon: Option<String>,
    /// Colores de la terminal de este host (id de un esquema de `lib/termschemes.ts`); si es
    /// None usa los de Settings → Terminal → Colors. Solo la interfaz lo mira.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term_scheme: Option<String>,
    /// Protocolo del explorador de archivos. Solo la persona lo usa.
    #[serde(default, skip_serializing_if = "FileProto::is_default")]
    pub file_proto: FileProto,
    /// Puerto de FTP / FTPS; None = 21.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_port: Option<u16>,
}

impl Host {
    pub fn is_serial(&self) -> bool {
        self.transport == Transport::Serial
    }

    /// Todas las direcciones por las que se llega: primero `hostname:port`, despues las de
    /// `alt_addrs` (sin repetir; las que no se entienden quedan afuera).
    pub fn addrs(&self) -> Vec<(String, u16)> {
        let mut out = vec![(self.hostname.clone(), self.port)];
        for a in &self.alt_addrs {
            if let Some(x) = parse_addr(a, self.port) {
                if !out.contains(&x) {
                    out.push(x);
                }
            }
        }
        out
    }
}

/// `host`, `host:puerto`, `[ipv6]:puerto` o una IPv6 sola (`fd7a:115c::1`). Sin puerto usa
/// `port`. None si esta vacia o el puerto no es un numero.
pub fn parse_addr(s: &str, port: u16) -> Option<(String, u16)> {
    let s = s.trim();
    let (host, p) = if let Some(rest) = s.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        match after {
            "" => (h, None),
            _ => (h, Some(after.strip_prefix(':')?)),
        }
    } else {
        match s.split_once(':') {
            // Mas de un ':' sin corchetes es una IPv6 sin puerto.
            Some((h, p)) if !p.contains(':') => (h, Some(p)),
            _ => (s, None),
        }
    };
    let port = match p {
        Some(p) => p.parse().ok().filter(|&n: &u16| n != 0)?,
        None => port,
    };
    (!host.is_empty() && !host.contains(char::is_whitespace)).then(|| (host.to_string(), port))
}

/// `host:puerto` como se guarda en `known_hosts`.
pub fn addr_key(host: &str, port: u16) -> String {
    format!("{host}:{port}")
}

impl VaultData {
    /// El usuario con el que se entra a un host: el suyo, o si esta vacio el de su
    /// credencial.
    pub fn user_of(&self, h: &Host) -> String {
        if !h.user.trim().is_empty() {
            return h.user.clone();
        }
        self.credentials.iter().find(|c| c.id == h.credential).map(|c| c.username.clone()).unwrap_or_default()
    }
}

fn default_port() -> u16 {
    22
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    #[serde(default)]
    pub policy: Policy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Solo lo que mira sin cambiar nada, segun lo que hace cada programa (`intent.rs` y la
    /// lista base de `policy`), o solo la lista `allow` si el host o grupo tiene una. Antes de
    /// la 3.0 era "read_only" (una lista de programas): se lee como Inspect.
    #[serde(rename = "inspect", alias = "read_only")]
    Inspect,
    /// Cada comando espera aprobacion en la interfaz.
    #[default]
    Approval,
    /// Todo menos lo prohibido. Los vaults de antes de la 1.0.2 guardaban este modo como
    /// "free": se lee como Guarded para no sacarle protecciones a nadie al actualizar.
    #[serde(alias = "free")]
    Guarded,
    /// Libertad total: ni lista de prohibidos ni chequeo de comandos escondidos. Siguen el
    /// enmascarado, la auditoria y los limites de tiempo, salida y frecuencia.
    #[serde(rename = "unrestricted")]
    Free,
    /// El agente no puede usar este host.
    Off,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Policy {
    #[serde(default)]
    pub mode: Mode,
    /// Comandos permitidos en modo Inspect. Vacio = lo que decide `intent.rs` con la lista
    /// base; con algo, solo esto.
    #[serde(default)]
    pub allow: Vec<String>,
    /// Prohibidos ademas de la lista global.
    #[serde(default)]
    pub deny: Vec<String>,
    /// Approval mode only: commands that run without asking when every part matches one of
    /// these rules or only looks (see `policy::evaluate_with`). Never with sudo. Usually
    /// proposed by `learn.rs` from what the person approved before.
    #[serde(default)]
    pub auto_approve: Vec<String>,
    #[serde(default = "d_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "d_output")]
    pub max_output_kb: usize,
    #[serde(default = "d_rate")]
    pub max_per_minute: u32,
    #[serde(default = "d_true")]
    pub allow_sudo: bool,
    /// Pasar archivos por SFTP (herramientas `download` y `upload` del MCP). Apagado por
    /// defecto: un vault de antes no lo tiene y se lee apagado. Solo hosts SSH; en solo
    /// lectura, solo bajar. Ver `transfer.rs`.
    #[serde(default)]
    pub files: bool,
    /// Tamano maximo de un archivo que pasa el agente, en KB (en las dos direcciones).
    #[serde(default = "d_file_kb")]
    pub max_file_kb: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            mode: Mode::Approval,
            allow: vec![],
            deny: vec![],
            auto_approve: vec![],
            timeout_secs: d_timeout(),
            max_output_kb: d_output(),
            max_per_minute: d_rate(),
            allow_sudo: true,
            files: false,
            max_file_kb: d_file_kb(),
        }
    }
}

fn d_timeout() -> u64 {
    60
}
fn d_output() -> usize {
    256
}
fn d_rate() -> u32 {
    30
}
fn d_true() -> bool {
    true
}
fn d_file_kb() -> usize {
    1024
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnownHost {
    /// "hostname:puerto"
    pub addr: String,
    pub fingerprint: String,
    pub algorithm: String,
}

/// Una PC (o un agente) con acceso. Se guarda solo el hash del token.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    pub created: String,
    #[serde(default)]
    pub expires: Option<String>,
    /// Vacio = todos los hosts.
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub revoked: bool,
}

/// Lo que ve el agente de un host: nunca IPs, puertos serie, usuarios ni credenciales.
#[derive(Clone, Debug, Serialize)]
pub struct AgentHostView {
    pub name: String,
    /// "ssh" o "serial": en una consola serial no hay shell, los comandos son los del equipo.
    pub transport: Transport,
    pub group: Option<String>,
    pub env: Env,
    pub tags: Vec<String>,
    pub description: String,
    pub mode: Mode,
    pub sudo: bool,
    /// Se puede pasar archivos con `download` / `upload`. Solo aparece si esta prendido, asi
    /// la respuesta de un host sin archivos queda igual que antes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        let p = |s| parse_addr(s, 22);
        assert_eq!(p("100.64.0.5"), Some(("100.64.0.5".into(), 22)));
        assert_eq!(p(" nas.tail1234.ts.net:2222 "), Some(("nas.tail1234.ts.net".into(), 2222)));
        assert_eq!(p("fd7a:115c:a1eb::5"), Some(("fd7a:115c:a1eb::5".into(), 22)));
        assert_eq!(p("[fd7a:115c:a1eb::5]:2200"), Some(("fd7a:115c:a1eb::5".into(), 2200)));
        assert_eq!(p("[::1]"), Some(("::1".into(), 22)));
        for bad in ["", "host:", "host:abc", "host:0", "host:70000", "[::1", "[::1]x", "a b"] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn addrs_puts_the_main_one_first_without_repeats() {
        let h = Host {
            hostname: "192.168.1.10".into(),
            port: 22,
            alt_addrs: vec!["100.64.0.5".into(), "192.168.1.10:22".into(), "bad:port".into(), "100.64.0.5:2222".into()],
            ..Default::default()
        };
        let a: Vec<String> = h.addrs().iter().map(|(h, p)| addr_key(h, *p)).collect();
        assert_eq!(a, ["192.168.1.10:22", "100.64.0.5:22", "100.64.0.5:2222"]);
    }
}
