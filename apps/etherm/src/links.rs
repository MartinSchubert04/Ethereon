//! Enlaces en la grilla: los de OSC 8, las URLs escritas en el texto y, segun `[links]`, lo que
//! digan las reglas del usuario (`[[links.rule]]`: `INC\d{7}` -> la URL del ticket) y las rutas de
//! Windows (con `:linea:columna`, que abre el editor configurado). Bajo el mouse se subrayan
//! (overlay.rs) y Ctrl+clic los abre.
//!
//! Abrir nunca ejecuta lo que dice la salida: las URLs solo de los tipos de `target` (web, mail,
//! archivos y editores); las plantillas de las reglas tienen que dar http(s) (se valida al leer la
//! config); un programa o script (`.exe`, `.ps1`, `.bat`, `.lnk`...) no se abre: se muestra en el
//! Explorador. En un enlace de OSC 8 el texto que se ve puede no ser el destino: por eso todo pasa
//! por `target`, tambien las pistas (hints.rs).

use std::sync::OnceLock;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;

use crate::emu::Listener;

/// Enlace bajo el mouse: fila visible, columnas [desde, hasta] y destino. `path`: es una ruta del
/// disco (con `:linea:columna` opcional), no una URL.
#[derive(Clone, PartialEq)]
pub struct Link {
    pub row: usize,
    pub from: usize,
    pub to: usize,
    pub url: String,
    pub path: bool,
}

pub fn url_regex() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r#"(?i)\b(?:https?|ftp|file)://[^\s"'<>`]+"#).unwrap())
}

/// Rutas absolutas de Windows (unidad o `\\servidor\recurso`), con `:linea:columna` opcional.
fn path_regex() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r#"(?:^|[\s"'(=\[])((?:[A-Za-z]:\\|\\\\[\w.$-]+\\)[^\s"'<>|*?:]*(?::\d+(?::\d+)?)?)"#).unwrap())
}

/// Enlace bajo la celda (`row` es la fila visible): uno de OSC 8, una URL escrita en el texto, una
/// regla del usuario o una ruta (si `[links] paths`). Con `[links] enabled = false`, ninguno.
pub fn link_at(term: &Term<Listener>, col: usize, row: usize) -> Option<Link> {
    let opts = crate::emu::options();
    if !opts.links {
        return None;
    }
    let cols = term.columns();
    let line = Line(row as i32 - term.grid().display_offset() as i32);
    let r = &term.grid()[line];
    if let Some(h) = r[Column(col)].hyperlink() {
        let same = |c: usize| r[Column(c)].hyperlink().is_some_and(|o| o == h);
        let mut from = col;
        while from > 0 && same(from - 1) {
            from -= 1;
        }
        let mut to = col;
        while to + 1 < cols && same(to + 1) {
            to += 1;
        }
        return Some(Link { row, from, to, url: h.uri().to_string(), path: false });
    }
    let mut text = String::new();
    let mut starts = Vec::with_capacity(cols);
    for c in 0..cols {
        starts.push(text.len());
        let cell = &r[Column(c)];
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            text.push(if cell.c == '\0' { ' ' } else { cell.c });
        }
    }
    // Las columnas de un rango de bytes, si contiene la del mouse.
    let span = |s: usize, e: usize| -> Option<(usize, usize)> {
        let from = starts.iter().position(|&b| b >= s)?;
        let to = starts.iter().rposition(|&b| b < e)?;
        (from..=to).contains(&col).then_some((from, to))
    };
    for m in url_regex().find_iter(&text) {
        let url = m.as_str().trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '\'', '"']);
        if let Some((from, to)) = span(m.start(), m.start() + url.len()) {
            return Some(Link { row, from, to, url: url.to_string(), path: false });
        }
    }
    for (re, template) in &opts.link_rules {
        for c in re.captures_iter(&text) {
            let m = c.get(0).unwrap();
            if let Some((from, to)) = span(m.start(), m.end()) {
                return Some(Link { row, from, to, url: expand(template, &c), path: false });
            }
        }
    }
    if opts.link_paths {
        for c in path_regex().captures_iter(&text) {
            let m = c.get(1).unwrap();
            let p = m.as_str().trim_end_matches(['.', ',', ';', ')', ']', '}', '\'', '"']);
            if let Some((from, to)) = span(m.start(), m.start() + p.len()) {
                return Some(Link { row, from, to, url: p.to_string(), path: true });
            }
        }
    }
    None
}

/// La plantilla de una regla con `$0`, `$1`... (o `${nombre}`) reemplazados por lo que coincidio,
/// con lo que no va en una URL codificado.
pub fn expand(template: &str, c: &regex::Captures) -> String {
    let enc = |s: &str| {
        let mut o = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                o.push(b as char);
            } else {
                o.push_str(&format!("%{b:02X}"));
            }
        }
        o
    };
    let mut out = String::new();
    let mut it = template.char_indices().peekable();
    while let Some((i, ch)) = it.next() {
        if ch != '$' {
            out.push(ch);
            continue;
        }
        let rest = &template[i + 1..];
        let (name, used) = if let Some(r) = rest.strip_prefix('{') {
            match r.find('}') {
                Some(e) => (&r[..e], e + 2),
                None => ("", 0),
            }
        } else {
            let n = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            (&rest[..n], n)
        };
        if used == 0 {
            out.push('$');
            continue;
        }
        let m = name.parse::<usize>().ok().and_then(|n| c.get(n)).or_else(|| c.name(name));
        out.push_str(&enc(m.map(|m| m.as_str()).unwrap_or("")));
        for _ in 0..used {
            it.next();
        }
    }
    out
}

/// Que hacer con una URL que vino en la salida.
#[derive(Debug, PartialEq)]
pub enum Target {
    /// Se la da a Windows tal cual.
    Url,
    /// Una ruta del disco (`file://`, o la ruta escrita): va por `open_path`.
    Path(String),
    /// No se abre: por que.
    No(String),
}

/// Programas que Windows abre con su propio tipo de URL y que los comandos usan de verdad en sus
/// enlaces (`rg --hyperlink-format=vscode`, delta): abren el archivo en el editor.
const EDITORS: &[&str] = &["vscode", "vscode-insiders", "vscodium", "cursor", "windsurf", "zed"];

/// Clasifica una URL. Lo que no esta en la lista no se abre: Windows tiene cientos de tipos
/// (`ms-msdt:`, `search-ms:`...) y una ruta suelta es un programa si termina en `.exe`.
pub fn target(url: &str) -> Target {
    let url = url.trim();
    let b = url.as_bytes();
    // C:\x o C:/x, sin file://.
    if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        return path(url);
    }
    let Some((scheme, rest)) = url.split_once(':') else { return Target::No("it has no address".into()) };
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "https" | "ftp" if rest.starts_with("//") => Target::Url,
        "mailto" => Target::Url,
        s if EDITORS.contains(&s) => Target::Url,
        "file" => {
            // file:///C:/x, file://localhost/C:/x o file://<esta PC>/C:/x.
            let Some(rest) = rest.strip_prefix("//") else { return Target::No("it is not a file address".into()) };
            let (host, p) = rest.split_once('/').unwrap_or((rest, ""));
            let here = std::env::var("COMPUTERNAME").unwrap_or_default();
            if host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$") {
                return path(&format!("//{host}/{}", crate::emu::percent_decode(p)));
            }
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") && !host.eq_ignore_ascii_case(&here) {
                return Target::No(format!("the file is on another computer ({host})"));
            }
            path(&crate::emu::percent_decode(p))
        }
        s if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) => Target::No("it is not an address".into()),
        s => Target::No(format!("Etherm does not open {s}: links")),
    }
}

/// Una ruta que vino en una URL. Las de red no: con solo mirarlas Windows le manda a ese servidor
/// las credenciales de la persona. (Las de WSL son de esta PC.)
fn path(p: &str) -> Target {
    let p = p.replace('/', "\\");
    let low = p.to_ascii_lowercase();
    if p.starts_with("\\\\") && !low.starts_with(r"\\wsl.localhost\") && !low.starts_with(r"\\wsl$\") {
        return Target::No("the file is on another computer".into());
    }
    // No van en un nombre de Windows, y una comilla cortaria el argumento del Explorador.
    if p.is_empty() || p.contains(['"', '<', '>', '|', '*', '?']) || p.contains(char::is_control) {
        return Target::No("it is not a valid path".into());
    }
    Target::Path(p)
}

/// Abre el enlace (Ctrl+clic). El error dice por que no.
pub fn open(l: &Link) -> Result<(), String> {
    if l.path {
        open_path(&crate::emu::options().editor, &l.url);
        return Ok(());
    }
    open_url(&l.url)
}

pub fn open_url(url: &str) -> Result<(), String> {
    match target(url) {
        Target::Url => crate::os::open(url.trim()),
        // La misma regla para programas que una ruta escrita.
        Target::Path(p) => open_path("", &p),
        Target::No(why) => return Err(why),
    }
    Ok(())
}

/// Extensiones que Windows ejecuta al abrirlas: esas se muestran en el Explorador.
const RUNS: &[&str] = &[
    "exe", "com", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp", "mst", "lnk", "scr", "hta", "cpl", "jar", "reg", "inf", "url", "appref-ms", "msc", "pif",
    "application", "gadget", "settingcontent-ms", "py", "pyw", "sh", "scf", "chm", "library-ms", "diagcab", "appx", "msix", "appxbundle", "msixbundle",
];

/// Separa `C:\x\a.log:12:5` en la ruta, la linea y la columna.
pub fn split_line(s: &str) -> (&str, Option<u32>, Option<u32>) {
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = s;
    for _ in 0..2 {
        match rest.rsplit_once(':') {
            Some((a, b)) if !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()) && a.len() > 1 => {
                parts.push(b);
                rest = a;
            }
            _ => break,
        }
    }
    parts.reverse();
    (rest, parts.first().and_then(|p| p.parse().ok()), parts.get(1).and_then(|p| p.parse().ok()))
}

/// Si abrir la ruta la ejecutaria.
pub fn runs(path: &str) -> bool {
    // Windows ignora los puntos y espacios del final, y `a.exe::$DATA` es `a.exe`.
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let path = name.split(':').next().unwrap_or(name).trim_end_matches(['.', ' ']);
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    RUNS.contains(&ext.as_str())
}

/// Abre una ruta: con linea y editor, en el editor; un programa o script, en el Explorador
/// (seleccionado); el resto, con su programa de Windows.
pub fn open_path(editor: &str, s: &str) {
    let (path, line, col) = split_line(s);
    if !editor.trim().is_empty() && !std::path::Path::new(path).is_dir() {
        if let Some(argv) = editor_command(editor, path, line, col) {
            spawn(&argv);
            return;
        }
    }
    if runs(path) {
        use std::os::windows::process::CommandExt;
        let _ = apart("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
        return;
    }
    crate::os::open(path);
}

/// Un programa que no hereda la entrada ni las salidas de Etherm: como pestaña de Ethereon son los
/// tubos por donde hablan (embed.rs), y un editor abierto los dejaria tomados o escribiria ahi.
fn apart(exe: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut c = std::process::Command::new(exe);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c
}

/// La linea de comandos del editor con `{path}`, `{line}` y `{col}` reemplazados, partida en
/// argumentos (las comillas agrupan). Sin shell en el medio: una ruta rara no puede agregar comandos.
pub fn editor_command(template: &str, path: &str, line: Option<u32>, col: Option<u32>) -> Option<Vec<String>> {
    let mut args: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for ch in template.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        args.push(cur);
    }
    let l = line.unwrap_or(1).to_string();
    let c = col.unwrap_or(1).to_string();
    let args: Vec<String> = args.iter().map(|a| a.replace("{path}", path).replace("{line}", &l).replace("{col}", &c)).collect();
    (!args.is_empty() && !args[0].is_empty()).then_some(args)
}

/// Busca el programa en el PATH (tambien `.cmd` y `.bat`, como `code`) y lo lanza sin consola.
fn spawn(argv: &[String]) {
    use std::os::windows::process::CommandExt;
    let prog = std::path::Path::new(&argv[0]);
    let found = if prog.extension().is_some() || prog.is_absolute() {
        Some(prog.to_path_buf())
    } else {
        std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).find_map(|d| ["exe", "cmd", "bat", "com"].iter().map(|e| d.join(prog).with_extension(e)).find(|f| f.is_file())))
    };
    if let Some(p) = found {
        // CREATE_NO_WINDOW: `code.cmd` no abre una consola.
        let _ = apart(p).args(&argv[1..]).creation_flags(0x0800_0000).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_and_paths() {
        let re = regex::Regex::new(r"INC(\d{7})|(?P<t>T-\d+)").unwrap();
        let c = re.captures("see INC0012345").unwrap();
        assert_eq!(expand("https://desk.example/i/$0?n=$1&x=$$", &c), "https://desk.example/i/INC0012345?n=0012345&x=$$");
        let c = re.captures("T-9 a").unwrap();
        assert_eq!(expand("https://t.example/${t}/$2", &c), "https://t.example/T-9/T-9");
        let re = regex::Regex::new(r"q=(.+)").unwrap();
        assert_eq!(expand("https://s.example/?q=$1", &re.captures("q=a b&c").unwrap()), "https://s.example/?q=a%20b%26c");
        assert_eq!(split_line(r"C:\x\a.log:12:5"), (r"C:\x\a.log", Some(12), Some(5)));
        assert_eq!(split_line(r"C:\x\a.log:12"), (r"C:\x\a.log", Some(12), None));
        assert_eq!(split_line(r"C:\x\a.log"), (r"C:\x\a.log", None, None));
        assert_eq!(split_line(r"C:"), ("C:", None, None));
        assert!(runs(r"C:\Users\me\Downloads\setup.EXE") && runs(r"C:\x\a.ps1") && runs(r"\\srv\s\x.lnk"));
        assert!(!runs(r"C:\x\a.log") && !runs(r"C:\x"));
        assert!(runs(r"C:\x\a.exe.") && runs(r"C:\x\a.bat ") && runs(r"C:\x\a.exe::$DATA") && runs("C:/x/a.exe"));
        assert_eq!(
            editor_command(r#"code -g "{path}:{line}:{col}""#, r"C:\a b\c.rs", Some(3), None).unwrap(),
            ["code", "-g", r"C:\a b\c.rs:3:1"]
        );
        // Lo que venga en la ruta queda en un solo argumento.
        assert_eq!(editor_command("notepad++ -n{line} {path}", r"C:\x & calc.exe", None, None).unwrap(), ["notepad++", "-n1", r"C:\x & calc.exe"]);
        assert!(editor_command("  ", "x", None, None).is_none());
    }

    /// Lo que escribe el programa abierto no sale por la salida de Etherm (con `spawn` y no `output`,
    /// que pondria tubos propios), y su entrada esta vacia.
    #[test]
    fn opened_programs_do_not_share_the_pipes() {
        // `sort` lee la entrada hasta el final: con la de Etherm heredada podria quedarse esperando.
        let mut c = apart("sort.exe").spawn().unwrap();
        assert!(c.stdin.is_none() && c.stdout.is_none() && c.stderr.is_none());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while c.try_wait().unwrap().is_none() {
            if std::time::Instant::now() > end {
                let _ = c.kill();
                panic!("espera una entrada que no es suya");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Lo que un enlace de la salida puede abrir, y lo que no.
    #[test]
    fn only_known_addresses_open() {
        for ok in ["https://a.example/x?y#z", "HTTP://a.example", "ftp://a/b", "mailto:a@b.example", "vscode://file/C:/x/a.rs:3:1"] {
            assert_eq!(target(ok), Target::Url, "{ok}");
        }
        let p = |s: &str| Target::Path(s.into());
        assert_eq!(target("file:///C:/a%20b/c.rs"), p(r"C:\a b\c.rs"));
        assert_eq!(target("FILE:///C:/x.exe"), p(r"C:\x.exe"));
        assert_eq!(target("file://localhost/C:/x.log"), p(r"C:\x.log"));
        assert_eq!(target(&format!("file://{}/C:/x.log", std::env::var("COMPUTERNAME").unwrap())), p(r"C:\x.log"));
        assert_eq!(target("file://wsl.localhost/Ubuntu/home/a/x.log"), p(r"\\wsl.localhost\Ubuntu\home\a\x.log"));
        assert_eq!(target(r"C:\x\a.exe"), p(r"C:\x\a.exe"));
        for no in [
            r"\\evil.example\share\x.exe",
            "//evil.example/share/x.exe",
            "file://evil.example/share/x.txt",
            "file://///evil.example/share/x.txt",
            "file:///%5C%5Cevil.example/share/x.txt",
            "file:///C:/x%22%20,calc.exe",
            "file:C:/x.exe",
            "file://",
            "ms-msdt:/id PCWDiagnostic",
            "search-ms:query=x&crumb=location:evil",
            "javascript:alert(1)",
            "https:calc.exe",
            "calc.exe",
            "",
            r"..\x.exe",
            "shell:startup",
        ] {
            assert!(matches!(target(no), Target::No(_)), "{no}: {:?}", target(no));
        }
    }
}
