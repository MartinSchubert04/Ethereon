//! El prompt: oh-my-posh sigue siendo el motor (plan §5.1); Etherm no dibuja prompts, arma su
//! config.
//!
//! - Base: el tema del usuario (`~/.posh/themes/athanor.omp.json`, o `illusi0n` si ese es el tema de
//!   athanor, como elige el perfil), que nunca se toca, o con `engine = "custom"` la copia de Etherm
//!   `shell/prompt.omp.json` (se hace del tema la primera vez; es del usuario: el editor de segmentos,
//!   `PromptDoc`, y las ediciones a mano cambian esa). Con `engine = "file"`, cualquier config de
//!   oh-my-posh del usuario (`[prompt] config`, que tampoco se toca y se vigila como etherm.toml).
//!   Con `engine = "off"` no hay oh-my-posh: no se genera nada y `etherm.ps1` pone el prompt de
//!   PowerShell (`runtime.ps1`).
//! - Encima, las opciones de `[prompt]`, `[prompt.show]` y `[prompt.colors]` (`generate`), y sale
//!   `shell/etherm.omp.json`, el que carga la shell. Sin ninguna opcion y con el tema, no se genera
//!   nada: el perfil sigue con su prompt.
//! - Vista previa: `oh-my-posh print primary|right|transient --config <borrador>` en otro hilo, con
//!   un tiempo maximo (`preview`).
//!
//! Todo se maneja como `serde_json::Value` (con el orden del archivo): los campos que Etherm no
//! conoce quedan como estaban.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value as J};

use crate::config::sections::shell::{Engine, PromptShow};
use crate::config::{resolve_color, Config, Palette};

/// La copia del usuario y lo que carga la shell (en `shell/`).
pub const COPY: &str = "prompt.omp.json";
pub const OUT: &str = "etherm.omp.json";

/// Donde estan los archivos de afuera (en las pruebas, carpetas propias).
#[derive(Clone, Debug)]
pub struct Paths {
    /// `~/.posh/themes`.
    pub themes: PathBuf,
    /// `~/.config/athanor` (el tema y la paleta).
    pub athanor: Option<PathBuf>,
    /// `<config>/shell`.
    pub shell: PathBuf,
}

impl Paths {
    pub fn from_env(shell: PathBuf) -> Paths {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Paths { themes: home.join(".posh").join("themes"), athanor: Some(home.join(".config").join("athanor")), shell }
    }

    /// El tema que usa el perfil en Etherm: `athanor`, o `illusi0n` si ese es el tema de athanor.
    pub fn theme(&self) -> PathBuf {
        let name = self.athanor.as_ref().and_then(|a| crate::config::schemes::read_first_line(&a.join("theme")));
        let name = if name.as_deref().unwrap_or("athanor") == "athanor" { "athanor" } else { "illusi0n" };
        self.themes.join(format!("{name}.omp.json"))
    }

    /// `ATHANOR_PALETTE`, que el tema usa para elegir su paleta (para las vistas previas).
    pub fn palette(&self) -> String {
        self.athanor.as_ref().and_then(|a| crate::config::schemes::read_first_line(&a.join("palette"))).unwrap_or_else(|| "srcery".into())
    }

    pub fn copy(&self) -> PathBuf {
        self.shell.join(COPY)
    }

    pub fn out(&self) -> PathBuf {
        self.shell.join(OUT)
    }
}

/// Hay que generar un prompt (la copia, o alguna opcion encima del tema).
pub fn needed(cfg: &Config) -> bool {
    let d = Config::default();
    cfg.prompt != d.prompt || cfg.prompt_show != d.prompt_show || cfg.prompt_colors != d.prompt_colors
}

fn colors(cfg: &Config) -> Vec<(&'static str, crate::config::ColorRef)> {
    let c = &cfg.prompt_colors;
    [("accent", &c.accent), ("muted", &c.muted), ("fg", &c.fg), ("dim", &c.dim), ("warn", &c.warn), ("red", &c.red), ("green", &c.green), ("lime", &c.lime), ("cyan", &c.cyan)]
        .into_iter()
        .filter_map(|(k, v)| v.get().map(|c| (k, *c)))
        .collect()
}

pub fn read_json(path: &Path) -> Result<J, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{}: {e}", path.display()))
}

/// Escribe si cambio (asi la fecha no cambia y la linea guardada de oh-my-posh sigue valiendo), por
/// un archivo temporal y despues reemplazando.
pub fn write_if_changed(path: &Path, text: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(true)
}

/// "Customize": la copia del tema en `shell/prompt.omp.json`, si todavia no esta. Devuelve su ruta.
pub fn customize(paths: &Paths) -> Result<PathBuf, String> {
    let copy = paths.copy();
    if !copy.exists() {
        let theme = paths.theme();
        let text = std::fs::read_to_string(&theme).map_err(|e| format!("{}: {e}", theme.display()))?;
        std::fs::create_dir_all(&paths.shell).map_err(|e| format!("{}: {e}", paths.shell.display()))?;
        std::fs::write(&copy, text).map_err(|e| format!("{}: {e}", copy.display()))?;
    }
    Ok(copy)
}

/// El archivo de oh-my-posh de `engine = "file"` (`[prompt] config`, con `~` y `%VARIABLES%`).
pub fn config_file(cfg: &Config) -> Result<PathBuf, String> {
    let c = cfg.prompt.config.trim();
    if c.is_empty() {
        return Err("Pick the oh-my-posh config file (Prompt file).".into());
    }
    Ok(crate::pty::expand(c))
}

/// Hay oh-my-posh (con `engine = "off"` la shell usa el prompt de PowerShell).
pub fn uses_omp(cfg: &Config) -> bool {
    cfg.prompt.engine != Engine::Off
}

/// La config de oh-my-posh de la que se parte.
pub fn base(cfg: &Config, paths: &Paths) -> Result<J, String> {
    match cfg.prompt.engine {
        Engine::Theme => read_json(&paths.theme()),
        Engine::Custom => read_json(&customize(paths)?),
        Engine::File => read_json(&config_file(cfg)?),
        Engine::Off => Err("The prompt is off (PowerShell's own).".into()),
    }
}

/// Lo que dibuja PowerShell sin oh-my-posh (`engine = "off"`), para la muestra de settings.
pub fn plain(cwd: &Path) -> Rendered {
    Rendered { primary: format!("PS {}> ", cwd.display()).into_bytes(), right: Vec::new(), transient: Vec::new() }
}

/// Un segmento que Etherm sabe agregar: la opcion de `[prompt.show]`, el tipo de oh-my-posh, si va a
/// la derecha, y su plantilla y color (de la paleta de athanor).
pub struct Kind {
    pub show: &'static str,
    pub kind: &'static str,
    pub right: bool,
    pub template: &'static str,
    pub color: &'static str,
}

pub static CATALOG: &[Kind] = &[
    Kind { show: "user", kind: "session", right: false, template: "{{ .UserName }}:", color: "p:muted" },
    Kind { show: "path", kind: "path", right: false, template: "<b>{{ .Path }}</b> ", color: "p:fg" },
    Kind { show: "git", kind: "git", right: false, template: "{{ .HEAD }} ", color: "p:accent" },
    Kind { show: "python", kind: "python", right: false, template: "\u{e235} {{ if .Venv }}{{ .Venv }} {{ end }}{{ .Full }} ", color: "p:green" },
    Kind { show: "node", kind: "node", right: false, template: "\u{e718} {{ .Full }} ", color: "p:green" },
    Kind { show: "status", kind: "status", right: true, template: "\u{2717} {{ .Code }} ", color: "p:red" },
    Kind { show: "duration", kind: "executiontime", right: true, template: "{{ .FormattedMs }} ", color: "p:dim" },
    Kind { show: "time", kind: "time", right: true, template: "{{ .CurrentDate | date .Format }}", color: "p:dim" },
    Kind { show: "admin", kind: "root", right: false, template: "\u{f0e7} ", color: "p:warn" },
    Kind { show: "os", kind: "os", right: false, template: "{{ .Icon }} ", color: "p:muted" },
    Kind { show: "shell", kind: "shell", right: false, template: "{{ .Name }} ", color: "p:dim" },
    Kind { show: "dotnet", kind: "dotnet", right: false, template: "\u{e77f} {{ .Full }} ", color: "p:cyan" },
    Kind { show: "go", kind: "go", right: false, template: "\u{e626} {{ .Full }} ", color: "p:cyan" },
    Kind { show: "rust", kind: "rust", right: false, template: "\u{e7a8} {{ .Full }} ", color: "p:warn" },
    Kind { show: "docker", kind: "docker", right: false, template: "\u{f308} {{ .Context }} ", color: "p:cyan" },
    Kind { show: "kubectl", kind: "kubectl", right: false, template: "\u{f10fe} {{ .Context }}{{ if .Namespace }}:{{ .Namespace }}{{ end }} ", color: "p:accent" },
    Kind { show: "aws", kind: "aws", right: false, template: "\u{f270} {{ .Profile }}{{ if .Region }}@{{ .Region }}{{ end }} ", color: "p:warn" },
    Kind { show: "az", kind: "az", right: false, template: "\u{ebd8} {{ .Name }} ", color: "p:cyan" },
    Kind { show: "battery", kind: "battery", right: true, template: "{{ if not .Error }}\u{f240} {{ .Percentage }}% {{ end }}", color: "p:dim" },
    Kind { show: "sysinfo", kind: "sysinfo", right: true, template: "\u{f2db} {{ round .PhysicalPercentUsed .Precision }}% ", color: "p:dim" },
];

/// Las opciones de `[prompt.show]` que empiezan prendidas (los segmentos del tema).
const THEME_KINDS: [&str; 8] = ["user", "path", "git", "python", "node", "status", "duration", "time"];

fn shown(s: &PromptShow, key: &str) -> bool {
    match key {
        "user" => s.user,
        "path" => s.path,
        "git" => s.git,
        "python" => s.python,
        "node" => s.node,
        "status" => s.status,
        "duration" => s.duration,
        "time" => s.time,
        "admin" => s.admin,
        "os" => s.os,
        "shell" => s.shell,
        "dotnet" => s.dotnet,
        "go" => s.go,
        "rust" => s.rust,
        "docker" => s.docker,
        "kubectl" => s.kubectl,
        "aws" => s.aws,
        "az" => s.az,
        "battery" => s.battery,
        "sysinfo" => s.sysinfo,
        _ => true,
    }
}

/// El bloque es el de la derecha (`rprompt`, o un `prompt` alineado a la derecha).
fn is_right(b: &J) -> bool {
    b.get("type").and_then(J::as_str) == Some("rprompt") || b.get("alignment").and_then(J::as_str) == Some("right")
}

fn blocks(j: &mut J) -> Option<&mut Vec<J>> {
    j.get_mut("blocks")?.as_array_mut()
}

fn segments(b: &mut J) -> Option<&mut Vec<J>> {
    b.get_mut("segments")?.as_array_mut()
}

fn kind_of(s: &J) -> &str {
    s.get("type").and_then(J::as_str).unwrap_or("")
}

/// Pone `obj.options.<key> = v` en cada segmento del tipo.
fn set_option(j: &mut J, kind: &str, key: &str, v: J) {
    for b in blocks(j).into_iter().flatten() {
        for s in segments(b).into_iter().flatten() {
            if kind_of(s) == kind {
                if let Some(o) = s.as_object_mut() {
                    let opts = o.entry("options").or_insert_with(|| json!({}));
                    if let Some(m) = opts.as_object_mut() {
                        m.insert(key.into(), v.clone());
                    }
                }
            }
        }
    }
}

fn has_palette_key(j: &J, key: &str) -> bool {
    j.get("palette").and_then(|p| p.get(key)).is_some()
}

/// La config que carga la shell: `base` con las opciones de `cfg` encima.
pub fn generate(cfg: &Config, pal: &Palette, mut j: J) -> J {
    let p = &cfg.prompt;
    let show = &cfg.prompt_show;
    // Segmentos que no van. En un archivo ajeno (`engine = "file"`) solo los que se apagaron: los
    // que empiezan apagados (os, root, kubectl...) son los que Etherm agrega, no los de ese tema.
    let foreign = cfg.prompt.engine == Engine::File;
    let hidden: Vec<&str> = CATALOG.iter().filter(|k| !shown(show, k.show) && !(foreign && !THEME_KINDS.contains(&k.show))).map(|k| k.kind).collect();
    for b in blocks(&mut j).into_iter().flatten() {
        if let Some(segs) = segments(b) {
            segs.retain(|s| !hidden.contains(&kind_of(s)));
        }
    }
    // Segmentos que se agregan (los que el tema no tiene): a la izquierda antes del simbolo, a la
    // derecha al principio.
    let present: Vec<String> = blocks(&mut j).into_iter().flatten().flat_map(|b| segments(b).into_iter().flatten().map(|s| kind_of(s).to_string()).collect::<Vec<_>>()).collect();
    let mut add_left = Vec::new();
    let mut add_right = Vec::new();
    for k in CATALOG.iter().filter(|k| shown(show, k.show) && !present.iter().any(|t| t == k.kind)) {
        // Los del tema (en `true` por defecto) que este tema no trae: nada.
        if THEME_KINDS.contains(&k.show) {
            continue;
        }
        let seg = json!({ "type": k.kind, "style": "plain", "foreground": k.color, "template": k.template });
        if k.right {
            add_right.push(seg);
        } else {
            add_left.push(seg);
        }
    }
    if let Some(bs) = blocks(&mut j) {
        if !add_left.is_empty() {
            if let Some(b) = bs.iter_mut().find(|b| !is_right(b)) {
                if let Some(segs) = segments(b) {
                    // Antes del simbolo final (un `text` al final), si lo hay.
                    let at = if segs.last().is_some_and(|s| kind_of(s) == "text") { segs.len() - 1 } else { segs.len() };
                    for (i, s) in add_left.into_iter().enumerate() {
                        segs.insert(at + i, s);
                    }
                }
            }
        }
        if !add_right.is_empty() {
            match bs.iter_mut().find(|b| is_right(b)) {
                Some(b) => {
                    if let Some(segs) = segments(b) {
                        for (i, s) in add_right.into_iter().enumerate() {
                            segs.insert(i, s);
                        }
                    }
                }
                None => bs.push(json!({ "type": "rprompt", "segments": add_right })),
            }
        }
        if !p.right {
            bs.retain(|b| !is_right(b));
        }
        // Vacios (sin segmentos) no sirven.
        bs.retain(|b| b.get("segments").and_then(J::as_array).is_none_or(|s| !s.is_empty()));
        if let Some(b) = bs.iter_mut().find(|b| !is_right(b)) {
            if let Some(nl) = p.newline.get() {
                if let Some(o) = b.as_object_mut() {
                    o.insert("newline".into(), J::Bool(*nl));
                }
            }
            if let Some(sym) = p.symbol.get() {
                if let Some(last) = segments(b).and_then(|s| s.last_mut()).filter(|s| kind_of(s) == "text") {
                    last["template"] = J::String(sym.clone());
                }
            }
        }
    }
    if let Some(style) = p.path_style.get() {
        set_option(&mut j, "path", "style", J::String(style.as_str().into()));
    }
    if let Some(f) = p.time_format.get() {
        set_option(&mut j, "time", "time_format", J::String(f.clone()));
    }
    if let Some(b) = p.git_fetch_status.get() {
        set_option(&mut j, "git", "fetch_status", J::Bool(*b));
    }
    if let Some(o) = j.as_object_mut() {
        if let Some(t) = p.console_title.get() {
            o.insert("console_title_template".into(), J::String(t.clone()));
        }
    }
    // El prompt corto despues de cada comando.
    if let Some(t) = p.transient.get() {
        let accent = has_palette_key(&j, "accent");
        let red = has_palette_key(&j, "red");
        if let Some(o) = j.as_object_mut() {
            if t.is_empty() {
                o.remove("transient_prompt");
            } else if let Some(tp) = o.get_mut("transient_prompt").and_then(J::as_object_mut) {
                tp.insert("template".into(), J::String(t.clone()));
            } else {
                let mut tp = Map::new();
                tp.insert("template".into(), J::String(t.clone()));
                tp.insert("background".into(), J::String("transparent".into()));
                if accent {
                    tp.insert("foreground".into(), J::String("p:accent".into()));
                }
                if red {
                    tp.insert("foreground_templates".into(), json!(["{{ if gt .Code 0 }}p:red{{ end }}"]));
                }
                o.insert("transient_prompt".into(), J::Object(tp));
            }
        }
    }
    // Colores: en la paleta y en cada una de `palettes.list` (la que elige ATHANOR_PALETTE gana).
    let cols = colors(cfg);
    if !cols.is_empty() {
        if let Some(o) = j.as_object_mut() {
            let pal_obj = o.entry("palette").or_insert_with(|| json!({}));
            for (k, c) in &cols {
                if let Some(m) = pal_obj.as_object_mut() {
                    m.insert((*k).into(), J::String(format!("#{:06X}", resolve_color(c, pal) & 0xFF_FFFF)));
                }
            }
            if let Some(list) = o.get_mut("palettes").and_then(|p| p.get_mut("list")).and_then(J::as_object_mut) {
                for (_, one) in list.iter_mut() {
                    if let Some(m) = one.as_object_mut() {
                        for (k, c) in &cols {
                            m.insert((*k).into(), J::String(format!("#{:06X}", resolve_color(c, pal) & 0xFF_FFFF)));
                        }
                    }
                }
            }
        }
    }
    j
}

/// Un segmento de la copia, para el editor.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub block: usize,
    pub index: usize,
    pub right: bool,
    pub kind: String,
    pub template: String,
    pub foreground: String,
    pub background: String,
    pub style: String,
}

/// La copia del prompt abierta para editar sus segmentos (el editor de la pagina Prompt). Solo
/// cambia lo que se le pide; el resto del archivo queda igual.
pub struct PromptDoc {
    path: PathBuf,
    pub json: J,
}

impl PromptDoc {
    pub fn open(path: &Path) -> Result<PromptDoc, String> {
        Ok(PromptDoc { path: path.to_path_buf(), json: read_json(path)? })
    }

    #[cfg(test)]
    pub fn from_text(path: &Path, text: &str) -> Result<PromptDoc, String> {
        let json = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        Ok(PromptDoc { path: path.to_path_buf(), json })
    }

    pub fn segments(&self) -> Vec<Segment> {
        let mut out = Vec::new();
        let get = |s: &J, k: &str| s.get(k).and_then(J::as_str).unwrap_or("").to_string();
        for (bi, b) in self.json.get("blocks").and_then(J::as_array).into_iter().flatten().enumerate() {
            for (si, s) in b.get("segments").and_then(J::as_array).into_iter().flatten().enumerate() {
                out.push(Segment { block: bi, index: si, right: is_right(b), kind: get(s, "type"), template: get(s, "template"), foreground: get(s, "foreground"), background: get(s, "background"), style: get(s, "style") });
            }
        }
        out
    }

    fn segment_mut(&mut self, block: usize, index: usize) -> Result<&mut J, String> {
        blocks(&mut self.json).and_then(|b| b.get_mut(block)).and_then(segments).and_then(|s| s.get_mut(index)).ok_or_else(|| format!("no segment {block}.{index}"))
    }

    /// Cambia `template`, `foreground`, `background` o `style` (vacio lo borra).
    pub fn set(&mut self, block: usize, index: usize, field: &str, value: &str) -> Result<(), String> {
        if !matches!(field, "template" | "foreground" | "background" | "style") {
            return Err(format!("{field} is not editable here"));
        }
        let s = self.segment_mut(block, index)?.as_object_mut().ok_or("not an object")?;
        if value.is_empty() {
            s.remove(field);
        } else {
            s.insert(field.into(), J::String(value.into()));
        }
        Ok(())
    }

    pub fn remove(&mut self, block: usize, index: usize) -> Result<J, String> {
        let segs = blocks(&mut self.json).and_then(|b| b.get_mut(block)).and_then(segments).ok_or("no such block")?;
        (index < segs.len()).then(|| segs.remove(index)).ok_or_else(|| "no such segment".into())
    }

    /// Mueve un segmento dentro de su bloque o a otro.
    pub fn move_to(&mut self, from: (usize, usize), to: (usize, usize)) -> Result<(), String> {
        let s = self.remove(from.0, from.1)?;
        let segs = blocks(&mut self.json).and_then(|b| b.get_mut(to.0)).and_then(segments).ok_or("no such block")?;
        segs.insert(to.1.min(segs.len()), s);
        Ok(())
    }

    /// Agrega un segmento del catalogo (o uno de texto) en `block`, en la posicion `index`.
    pub fn add(&mut self, block: usize, index: usize, kind: &str) -> Result<(), String> {
        let seg = match CATALOG.iter().find(|k| k.kind == kind) {
            Some(k) => json!({ "type": k.kind, "style": "plain", "foreground": k.color, "template": k.template }),
            None if kind == "text" => json!({ "type": "text", "style": "plain", "template": "" }),
            None => return Err(format!("unknown segment {kind}")),
        };
        let segs = blocks(&mut self.json).and_then(|b| b.get_mut(block)).and_then(segments).ok_or("no such block")?;
        segs.insert(index.min(segs.len()), seg);
        Ok(())
    }

    pub fn text(&self) -> String {
        let mut t = serde_json::to_string_pretty(&self.json).unwrap_or_default();
        t.push('\n');
        t
    }

    pub fn save(&self) -> Result<(), String> {
        write_if_changed(&self.path, &self.text()).map(|_| ()).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

/// Los prompts dibujados por oh-my-posh, como bytes VT (sin las marcas OSC).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rendered {
    pub primary: Vec<u8>,
    pub right: Vec<u8>,
    pub transient: Vec<u8>,
}

/// Saca las secuencias OSC (`ESC ] ... BEL` o `ESC ] ... ESC \`): marcas de prompt, carpeta.
pub fn strip_osc(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0x1b && b.get(i + 1) == Some(&b']') {
            i += 2;
            while i < b.len() && b[i] != 0x07 && !(b[i] == 0x1b && b.get(i + 1) == Some(&b'\\')) {
                i += 1;
            }
            i += if b.get(i) == Some(&0x07) { 1 } else { 2 };
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Corre el comando y devuelve su salida, o error si tarda mas que `limit` (y lo mata).
pub fn run(mut cmd: Command, limit: Duration) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: sin consola que aparezca.
    cmd.creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t0.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("oh-my-posh took more than {} ms", limit.as_millis()));
            }
        }
    }
    reader.join().map_err(|_| "reader".to_string())
}

/// Dibuja `json` con oh-my-posh: el prompt de la izquierda, el de la derecha y el corto, como
/// quedarian en `cwd` despues de un comando que tardo 3,5 s.
pub fn render(json: &J, paths: &Paths, cwd: &Path, width: u16, limit: Duration) -> Result<Rendered, String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // El borrador va al lado de etherm.omp.json, nunca encima.
    let draft = paths.shell.join(format!("preview-{}-{n}.omp.json", std::process::id()));
    std::fs::create_dir_all(&paths.shell).map_err(|e| e.to_string())?;
    std::fs::write(&draft, serde_json::to_string(json).unwrap_or_default()).map_err(|e| e.to_string())?;
    let palette = paths.palette();
    let one = |kind: &str| {
        let mut c = Command::new("oh-my-posh.exe");
        c.args(["print", kind, "--config"]).arg(&draft).args(["--shell", "pwsh", "--pwd"]).arg(cwd).args(["--status", "0", "--execution-time", "3500", "--terminal-width", &width.to_string()]);
        c.env("ATHANOR_PALETTE", &palette).env_remove("POSH_SESSION_ID");
        run(c, limit).map(|b| strip_osc(&b))
    };
    let r = (|| Ok(Rendered { primary: one("primary")?, right: one("right")?, transient: if json.get("transient_prompt").is_some() { one("transient")? } else { Vec::new() } }))();
    let _ = std::fs::remove_file(&draft);
    r
}

/// `render` en otro hilo (2 s como maximo cada uno), para la muestra de settings: quien la llama
/// espera ~150 ms sin cambios antes de pedirla y se queda con la ultima. `done` corre en ese hilo
/// cuando el resultado ya esta en el canal (settings despierta a la ventana).
pub fn preview(json: J, paths: Paths, cwd: PathBuf, width: u16, done: impl FnOnce() + Send + 'static) -> Receiver<Result<Rendered, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("prompt-preview".into()).spawn(move || {
        if tx.send(render(&json, &paths, &cwd, width, Duration::from_secs(2))).is_ok() {
            done();
        }
    });
    rx
}

/// Los colores de la paleta que usa `json` (`p:nombre` -> rgb): la de `palettes.list` que elige
/// `palette` (ATHANOR_PALETTE) encima de `palette`. Solo los `#rrggbb`.
pub fn palette_colors(json: &J, palette: &str) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    let chosen = json.get("palettes").and_then(|p| p.get("list")).and_then(|l| l.get(palette));
    for src in [json.get("palette"), chosen].into_iter().flatten() {
        for (k, v) in src.as_object().into_iter().flatten() {
            let Some(c) = v.as_str().filter(|v| v.starts_with('#')).and_then(crate::config::schemes::hex) else { continue };
            match out.iter_mut().find(|(n, _)| n == k) {
                Some(e) => e.1 = c,
                None => out.push((k.clone(), c)),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Auto;
    use crate::config::schemes::ETHEREON_NEOVIM;
    use crate::config::sections::shell::PathStyle;
    use crate::config::ColorRef;

    pub const ATHANOR: &str = include_str!("../../shell/golden/athanor.omp.json");

    fn athanor() -> J {
        serde_json::from_str(ATHANOR).unwrap()
    }

    fn types(j: &J, right: bool) -> Vec<String> {
        j["blocks"].as_array().unwrap().iter().filter(|b| is_right(b) == right).flat_map(|b| b["segments"].as_array().unwrap().iter().map(|s| kind_of(s).to_string())).collect()
    }

    /// Sin opciones: la misma config, campo por campo y en el mismo orden.
    #[test]
    fn defaults_change_nothing() {
        let cfg = Config::default();
        assert!(!needed(&cfg));
        let out = generate(&cfg, &ETHEREON_NEOVIM.palette(), athanor());
        assert_eq!(serde_json::to_string_pretty(&out).unwrap(), serde_json::to_string_pretty(&athanor()).unwrap());
        // El orden de las claves es el del archivo.
        assert!(serde_json::to_string(&out).unwrap().starts_with("{\"$schema\""));
    }

    #[test]
    fn options_apply() {
        let mut cfg = Config::default();
        cfg.prompt.right = false;
        cfg.prompt.newline = Auto::Set(true);
        cfg.prompt.symbol = Auto::Set("λ ".into());
        cfg.prompt.transient = Auto::Set("❯ ".into());
        cfg.prompt.path_style = Auto::Set(PathStyle::Folder);
        cfg.prompt_show.python = false;
        cfg.prompt_show.kubectl = true;
        cfg.prompt_colors.accent = Auto::Set(ColorRef::Ansi(4));
        assert!(needed(&cfg));
        let pal = ETHEREON_NEOVIM.palette();
        let j = generate(&cfg, &pal, athanor());
        assert_eq!(types(&j, true), Vec::<String>::new());
        assert_eq!(types(&j, false), ["text", "session", "path", "git", "node", "kubectl", "text"]);
        let left = &j["blocks"][0];
        assert_eq!(left["newline"], J::Bool(true));
        assert_eq!(left["segments"].as_array().unwrap().last().unwrap()["template"], "λ ");
        assert_eq!(left["segments"][2]["options"]["style"], "folder");
        assert_eq!(left["segments"][2]["options"]["folder_separator_icon"], "/");
        assert_eq!(j["transient_prompt"]["template"], "❯ ");
        assert_eq!(j["transient_prompt"]["foreground"], "p:accent");
        let blue = format!("#{:06X}", pal.ansi[4]);
        assert_eq!(j["palette"]["accent"], J::String(blue.clone()));
        assert_eq!(j["palettes"]["list"]["umber"]["accent"], J::String(blue));
        // Lo que Etherm no conoce queda.
        assert_eq!(j["pwd"], "osc7");
        assert_eq!(j["palettes"]["template"], "{{ .Env.ATHANOR_PALETTE }}");
        // Transitorio vacio: se saca.
        cfg.prompt.transient = Auto::Set(String::new());
        assert!(generate(&cfg, &pal, j).get("transient_prompt").is_none());
    }

    #[test]
    fn right_extras_and_hidden() {
        let mut cfg = Config::default();
        cfg.prompt_show.time = false;
        cfg.prompt_show.sysinfo = true;
        let j = generate(&cfg, &ETHEREON_NEOVIM.palette(), athanor());
        assert_eq!(types(&j, true), ["sysinfo", "status", "executiontime"]);
        // Sin bloque derecho, se crea.
        let mut cfg2 = Config::default();
        cfg2.prompt_show.status = false;
        cfg2.prompt_show.duration = false;
        cfg2.prompt_show.time = false;
        let j2 = generate(&cfg2, &ETHEREON_NEOVIM.palette(), athanor());
        assert_eq!(j2["blocks"].as_array().unwrap().len(), 1);
        cfg2.prompt_show.battery = true;
        let j3 = generate(&cfg2, &ETHEREON_NEOVIM.palette(), athanor());
        assert_eq!(types(&j3, true), ["battery"]);
    }

    /// El editor de la copia: cambia solo lo pedido y el resto del archivo vuelve igual.
    #[test]
    fn doc_roundtrip_keeps_unknown_fields() {
        let text = r#"{"x_mine": {"a": [1, 2]}, "blocks": [{"type": "prompt", "alignment": "left", "segments": [{"type": "path", "foreground": "p:fg", "template": "{{ .Path }}", "properties": {"legacy": true}}, {"type": "text", "template": "> "}]}], "version": 4}"#;
        let p = std::env::temp_dir().join(format!("etherm-test-prompt-{}.json", std::process::id()));
        let mut d = PromptDoc::from_text(&p, text).unwrap();
        let segs = d.segments();
        assert_eq!(segs.len(), 2);
        assert_eq!((segs[0].kind.as_str(), segs[0].foreground.as_str()), ("path", "p:fg"));
        d.set(0, 0, "foreground", "#ff0000").unwrap();
        d.add(0, 1, "git").unwrap();
        d.move_to((0, 2), (0, 0)).unwrap();
        assert!(d.set(0, 0, "type", "x").is_err());
        d.save().unwrap();
        let back = PromptDoc::open(&p).unwrap();
        assert_eq!(back.json["x_mine"]["a"][1], 2);
        assert_eq!(back.json["version"], 4);
        let kinds: Vec<String> = back.segments().into_iter().map(|s| s.kind).collect();
        assert_eq!(kinds, ["text", "path", "git"]);
        assert_eq!(back.json["blocks"][0]["segments"][1]["properties"]["legacy"], true);
        assert_eq!(back.json["blocks"][0]["segments"][1]["foreground"], "#ff0000");
        assert!(back.text().starts_with("{\n  \"x_mine\""));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn osc_is_stripped() {
        assert_eq!(strip_osc(b"\x1b]133;A\x07\x1b[31m@\x1b[0m\x1b]7;file://x\x1b\\ok"), b"\x1b[31m@\x1b[0mok");
    }

    /// Un oh-my-posh colgado no traba la vista previa: a los `limit` se lo mata.
    #[test]
    fn runner_times_out() {
        let mut c = Command::new("cmd.exe");
        c.args(["/c", "ping -n 6 127.0.0.1 >nul"]);
        let t0 = Instant::now();
        let r = run(c, Duration::from_millis(300));
        assert!(r.is_err() && t0.elapsed() < Duration::from_secs(3), "{r:?}");
        let mut c = Command::new("cmd.exe");
        c.args(["/c", "echo hola"]);
        assert_eq!(run(c, Duration::from_secs(5)).unwrap(), b"hola\r\n");
    }

    #[test]
    fn customize_copies_once() {
        let d = std::env::temp_dir().join(format!("etherm-test-custom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("themes")).unwrap();
        std::fs::write(d.join("themes").join("athanor.omp.json"), ATHANOR).unwrap();
        let paths = Paths { themes: d.join("themes"), athanor: None, shell: d.join("shell") };
        let mut cfg = Config::default();
        cfg.prompt.engine = Engine::Custom;
        assert_eq!(base(&cfg, &paths).unwrap(), athanor());
        std::fs::write(paths.copy(), "{\"blocks\": []}").unwrap();
        assert_eq!(base(&cfg, &paths).unwrap(), json!({"blocks": []}));
        cfg.prompt.engine = Engine::Theme;
        assert_eq!(base(&cfg, &paths).unwrap(), athanor());
        let _ = std::fs::remove_dir_all(&d);
    }
}
