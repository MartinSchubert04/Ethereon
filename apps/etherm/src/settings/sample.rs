//! "Sample": lo que muestra la grilla en vez de la pestaña cuando se elige en settings, para ver
//! un esquema, una fuente o el resaltado con todo lo que suele aparecer: un prompt como el de
//! athanor, una linea de PSReadLine con su prediccion, un listado con colores, un diff de git,
//! ping, logs, IPs / MACs / URLs / rutas, un bloque de systemd, los 16 y los 256 colores, los
//! estilos de texto y de subrayado, lineas de caja e iconos de Nerd Font.
//!
//! Es una emulacion propia (`Emu` sin shell), del tamaño de la grilla, que se alimenta con estos
//! bytes; se dibuja con la paleta y el resaltado de ahora, asi sigue los cambios en vivo. El prompt
//! es el que dibuja oh-my-posh con la config de ahora cuando ya llego (`App::prompt_preview`); antes,
//! uno parecido al de athanor. En las paginas Prompt y PSReadLine la muestra es otra, la de la shell
//! (`shell::sample::lines`).

use std::fmt::Write;

const E: &str = "\x1b";

fn rgb(r: u8, g: u8, b: u8) -> String {
    format!("{E}[38;2;{r};{g};{b}m")
}

/// El prompt y una linea de comandos: `prompt` es el de oh-my-posh (`print primary`, sin las marcas
/// OSC); sin el, uno como el de athanor.
fn prompt_lines(cmd: &str, prompt: Option<&[u8]>) -> String {
    let mut s = String::new();
    if let Some(p) = prompt.filter(|p| !p.is_empty()) {
        // oh-my-posh termina el prompt sin salto de linea; uno con "newline" empieza con uno.
        let p = String::from_utf8_lossy(p).replace("\r\n", "\n").replace('\n', "\r\n");
        let _ = write!(s, "{}\x1b[0m{cmd}", p.trim_start_matches("\r\n"));
        return s;
    }
    let (amber, dim, text) = (rgb(0xFB, 0xB8, 0x29), rgb(0x91, 0x81, 0x75), rgb(0xFC, 0xE8, 0xC3));
    let _ = write!(s, "{amber}@ {text}you{dim} in {amber}~\\Desktop\\etherm{dim} on {E}[38;2;81;159;80m\u{e0a0} main{dim} \u{f00c} 0.4s{E}[0m\r\n");
    let _ = write!(s, "{amber}\u{276f}{E}[0m {cmd}");
    s
}

/// `Get-ChildItem ... | Where-Object { ... }  # big logs` con los colores de PSReadLine por token.
fn psreadline_line() -> String {
    let c = |n: u8, t: &str| format!("{E}[{n}m{t}{E}[0m");
    format!(
        "{}{}{}{}{} {} {}{}{}{}{}{}",
        c(93, "Get-ChildItem"),
        c(90, " -Path "),
        c(37, "$HOME\\Desktop"),
        c(90, " -Filter "),
        c(37, "*.log"),
        c(37, "|"),
        c(93, "Where-Object"),
        c(37, " { "),
        c(92, "$_"),
        c(37, ".Length "),
        c(90, "-gt "),
        c(97, "1MB }")
    ) + &format!("{E}[38;5;242m  # big logs{E}[0m")
}

/// Solo el prompt, para abajo de la vista previa del splash: el de oh-my-posh o, sin el, el de
/// PowerShell.
pub fn prompt_only(prompt: Option<&[u8]>, cwd: Option<&str>) -> Vec<u8> {
    match prompt.filter(|p| !p.is_empty()) {
        Some(p) => prompt_lines("", Some(p)).into_bytes(),
        None => format!("PS {}> ", cwd.unwrap_or("C:\\")).into_bytes(),
    }
}

/// Los bytes de la muestra para una grilla de `cols` columnas, con el prompt de oh-my-posh si ya esta.
pub fn bytes(cols: usize, prompt: Option<&[u8]>) -> Vec<u8> {
    let mut s = String::new();
    s += &format!("{E}[0m{E}[H");
    s += &prompt_lines("ls -la ~\\Desktop\\etherm", prompt);
    s += "\r\n";
    // Un listado con los colores de siempre.
    let entries: [(&str, &str, &str); 6] = [
        ("d----", "01;34", "src"),
        ("d----", "01;34", "shaders"),
        ("-a---", "00", "Cargo.toml"),
        ("-a---", "01;32", "etherm.exe"),
        ("-a---", "01;35", "logo.png"),
        ("-a---", "00;36", "README.md -> docs/README.md"),
    ];
    for (mode, color, name) in entries {
        let _ = write!(s, "{mode}  12/11/2026  10:42 {:>8}  {E}[{color}m{name}{E}[0m\r\n", if mode.starts_with('d') { "" } else { "4,096" });
    }
    s += "\r\n";
    s += &format!("{E}[1mdiff --git a/src/main.rs b/src/main.rs{E}[0m\r\n");
    s += &format!("{E}[36m@@ -12,7 +12,8 @@{E}[0m fn run() -> Result<(), String> {{\r\n");
    s += &format!("{E}[31m-    let cfg = config::load();{E}[0m\r\n");
    s += &format!("{E}[32m+    let cfg = config::load_all(None);{E}[0m\r\n");
    s += &format!("{E}[32m+    settings::open(&cfg);{E}[0m\r\n");
    s += "\r\n";
    s += "Reply from 192.168.1.1: bytes=32 time=3ms TTL=64\r\n";
    s += "Request timed out.\r\n";
    s += "2026-12-11 10:42:07 ERROR  connection refused (os error 10061)\r\n";
    s += "2026-12-11 10:42:08 WARN   retrying in 5s\r\n";
    s += "2026-12-11 10:42:13 INFO   connected, all good\r\n";
    s += "eth0: inet 10.0.0.12/24  ether 3c:22:fb:9a:01:7e  https://example.com/docs  C:\\Users\\you\\.config\\etherm\\etherm.toml\r\n";
    s += &format!("{E}[1;32m\u{25cf}{E}[0m nginx.service - A high performance web server\r\n");
    s += &format!("     Active: {E}[1;32mactive (running){E}[0m since Thu 2026-12-11 09:12:44 UTC; 1h 29min ago\r\n");
    s += "\r\n";
    // Los 16 colores (fondo y texto) y la rampa de 256.
    for row in 0..2u8 {
        for i in 0..8u8 {
            let n = row * 8 + i;
            let _ = write!(s, "{E}[48;5;{n}m    {E}[0m");
        }
        s += "  ";
        for i in 0..8u8 {
            let n = row * 8 + i;
            let _ = write!(s, "{E}[38;5;{n}m{n:>3} {E}[0m");
        }
        s += "\r\n";
    }
    let ramp = cols.saturating_sub(2).min(72);
    for i in 0..ramp {
        let n = 16 + (i * 216 / ramp.max(1)) as u32;
        let _ = write!(s, "{E}[48;5;{n}m {E}[0m");
    }
    s += "\r\n";
    for i in 0..ramp.min(24) {
        let _ = write!(s, "{E}[48;5;{}m   {E}[0m", 232 + i);
    }
    s += "\r\n\r\n";
    // Estilos.
    s += &format!("{E}[1mbold{E}[0m  {E}[3mitalic{E}[0m  {E}[2mfaint{E}[0m  {E}[4munderline{E}[0m  {E}[4:2mdouble{E}[0m  {E}[4:3;58;5;9mcurly{E}[0m  {E}[4:4mdotted{E}[0m  {E}[4:5mdashed{E}[0m  {E}[9mstrike{E}[0m  {E}[7minverse{E}[0m\r\n");
    s += "\u{250c}\u{2500}\u{252c}\u{2500}\u{2510} \u{256d}\u{2500}\u{2500}\u{256e} \u{2554}\u{2550}\u{2557} \u{2591}\u{2592}\u{2593}\u{2588} \u{2581}\u{2582}\u{2583}\u{2584}\u{2585}\u{2586}\u{2587}\u{2588}   \u{f121} \u{e7a8} \u{f489} \u{f023} \u{f07b} \u{e702} \u{f1d3} \u{e795}\r\n";
    s += "\u{2514}\u{2500}\u{2534}\u{2500}\u{2518} \u{2570}\u{2500}\u{2500}\u{256f} \u{255a}\u{2550}\u{255d}  0O 1lI {} [] => != <= ~~\r\n";
    s += "\r\n";
    s += &prompt_lines(&psreadline_line(), prompt);
    s.into_bytes()
}

#[cfg(test)]
mod tests {
    /// La muestra entra en una emulacion sin romper nada y deja el cursor en la linea del prompt.
    #[test]
    fn sample_feeds() {
        use alacritty_terminal::grid::Dimensions;
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = std::sync::Arc::new(crate::emu::Shared::new(crate::config::schemes::ETHEREON_NEOVIM.palette()));
        let mut e = crate::emu::Emu::new(185, 44, crate::emu::Listener { tx, shared });
        e.feed(&super::bytes(185, None));
        assert!(e.term.grid().cursor.point.line.0 > 20);
        assert_eq!(e.term.grid().history_size(), 0);
        // Con el prompt de oh-my-posh (de una linea, o con la linea en blanco de "newline"), igual.
        for p in [&b"\x1b[38;2;1;2;3m@ \x1b[0m~ \xe2\x9d\xaf "[..], b"\n\x1b[1mx\x1b[0m \xe2\x9d\xaf "] {
            let (tx, _rx) = std::sync::mpsc::channel();
            let shared = std::sync::Arc::new(crate::emu::Shared::new(crate::config::schemes::ETHEREON_NEOVIM.palette()));
            let mut e = crate::emu::Emu::new(185, 44, crate::emu::Listener { tx, shared });
            e.feed(&super::bytes(185, Some(p)));
            assert_eq!(e.term.grid().history_size(), 0);
            let first: String = (0..10).map(|c| e.term.grid()[alacritty_terminal::index::Line(0)][alacritty_terminal::index::Column(c)].c).collect();
            assert!(first.starts_with("@ ~ \u{276f} ls") || first.starts_with("x \u{276f} ls"), "{first:?}");
        }
    }
}
