//! Pegar (Ctrl+V, Ctrl+Shift+V, clic derecho sin seleccion): el portapapeles va a la shell, entre
//! las marcas de pegado si la aplicacion las pidio (input.rs, sin ESC adentro), o a la busqueda si
//! esta abierta.
//!
//! `[paste]` agrega, apagado por defecto: preguntar antes de pegar varias lineas, mucho texto o
//! comandos riesgosos (sudo, rm -rf, reload, write erase...) o lo que coincida con una expresion
//! del usuario (la pregunta es una barra en la grilla, hints.rs: Enter pega, Esc no); sacar el
//! salto de linea final (una linea copiada no se ejecuta sola) y los demas caracteres de control.
//!
//! Sin texto pero con una imagen en el portapapeles, Ctrl+V manda la tecla de `[paste] image`
//! (Alt+V por defecto): la aplicacion lee la imagen ella misma (Claude Code en Windows pega
//! imagenes con Alt+V; Ctrl+V es la de pegar texto, que toma la terminal).

use std::sync::OnceLock;

use alacritty_terminal::term::TermMode;

use crate::config::sections::terminal::{Paste, PasteImage, WarnLines};
use crate::hints::Hints;
use crate::{input, os, App};

impl App {
    pub(crate) fn paste(&mut self) {
        let Some(text) = os::paste(self.hwnd) else {
            if self.tab().v.search.is_none() && os::clipboard_has_image() {
                if let Some(key) = image_key(self.cfg.paste.image) {
                    self.write(key);
                }
            }
            return;
        };
        if self.search_paste(&text) {
            return;
        }
        self.paste_text(text);
    }

    /// Pega `text` en la shell, o antes pregunta si `[paste]` lo pide.
    pub(crate) fn paste_text(&mut self, text: String) {
        let text = prepare(&text, &self.cfg.paste);
        if text.is_empty() {
            return;
        }
        if let Some(why) = warning(&text, &self.cfg.paste, self.bracketed()) {
            let t = self.tab_mut();
            t.v.search = None;
            t.v.hints = Some(Hints::Paste { text, why });
            self.render();
            return;
        }
        self.paste_now(&text);
    }

    /// Pega sin preguntar (ya preparado).
    pub(crate) fn paste_now(&mut self, text: &str) {
        let b = input::paste(text, self.bracketed());
        self.write(&b);
    }

    /// La aplicacion pidio marcas de pegado y la config las deja.
    fn bracketed(&self) -> bool {
        self.cfg.paste.bracketed && self.tab().emu.lock().unwrap().term.mode().contains(TermMode::BRACKETED_PASTE)
    }
}

/// Lo que se manda a la aplicacion al pegar una imagen (`[paste] image`).
pub fn image_key(k: PasteImage) -> Option<&'static [u8]> {
    match k {
        PasteImage::AltV => Some(b"\x1bv"),
        PasteImage::CtrlV => Some(b"\x16"),
        PasteImage::Nothing => None,
    }
}

/// El texto como se va a pegar: sin el salto final y sin caracteres de control, si se pidio.
pub fn prepare(text: &str, cfg: &Paste) -> String {
    let mut t = text;
    if cfg.trim_final_newline {
        t = t.trim_end_matches(['\r', '\n']);
    }
    if cfg.strip_controls {
        t.chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\r' | '\n')).collect()
    } else {
        t.to_string()
    }
}

/// Comandos que conviene confirmar: los que suben privilegios, borran, formatean o reinician (en
/// posicion de comando, asi "su" en una oracion no cuenta), tambien los de los equipos de red.
fn risky() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    R.get_or_init(|| {
        regex::Regex::new(
            r"(?im)(?:^|[;&|(`]|\$\()\s*(?:su(?:\s+-\w*|\s+root)?\s*(?:$|[;&|])|(?:sudo|doas|shutdown|reboot|halt|poweroff|reload|mkfs(?:\.\w+)?|format\s+[a-z]:|init\s+[06]|write\s+erase|erase\s+\S+|(?:Stop|Restart)-Computer|kubectl\s+delete|terraform\s+destroy)\b)|\brm\s+(?:-\w*\s+)*-\w*[rf]|\bdd\s+[^\n]*\bof=|\bRemove-Item\b[^\n]*-Recurse|\bdelete\s+(?:/force\s+)?\w*flash:|\bdrop\s+(?:database|table)\b",
        )
        .unwrap()
    })
}

/// Por que preguntar antes de pegar, o nada. `bracketed`: la aplicacion pidio marcas de pegado (sin
/// ellas, cada linea se ejecuta).
pub fn warning(text: &str, cfg: &Paste, bracketed: bool) -> Option<String> {
    let mut why: Vec<String> = Vec::new();
    // Un `\r` solo tambien es un Enter para la shell.
    let lines = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n").split(['\r', '\n']).count();
    let multi = match cfg.warn_multiline {
        WarnLines::Off => false,
        WarnLines::Auto => !bracketed,
        WarnLines::Always => true,
    };
    if multi && lines > 1 {
        why.push(format!("{lines} lines"));
    }
    if cfg.warn_bytes > 0 && text.len() > cfg.warn_bytes as usize {
        why.push(if text.len() >= 10 * 1024 { format!("{} KB", text.len() / 1024) } else { format!("{} bytes", text.len()) });
    }
    if cfg.warn_dangerous {
        if let Some(m) = risky().find(text) {
            let cmd = m.as_str().trim_start_matches([';', '&', '|', '(', '`', '$']).trim();
            why.push(format!("contains \"{}\"", cmd.chars().take(30).collect::<String>()));
        }
    }
    if !cfg.warn_regex.is_empty() {
        // Una expresion mala no bloquea el pegado (el error se ve en la config del drawer).
        if let Ok(re) = crate::config::sections::terminal::compile(&cfg.warn_regex, crate::config::sections::terminal::Case::Smart) {
            if let Some(m) = re.find(text) {
                why.push(format!("matches \"{}\"", m.as_str().chars().take(30).collect::<String>()));
            }
        }
    }
    (!why.is_empty()).then(|| why.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_change_nothing() {
        let p = Paste::default();
        let t = "line 1\r\nline 2\x07\n";
        assert_eq!(prepare(t, &p), t);
        assert_eq!(warning(t, &p, false), None);
        assert_eq!(warning(&"x".repeat(1 << 20), &p, false), None);
        assert_eq!(warning("sudo rm -rf /", &p, false), None);
    }

    #[test]
    fn warnings() {
        let mut p = Paste { warn_multiline: WarnLines::Auto, ..Default::default() };
        assert_eq!(warning("a\nb\n", &p, false).as_deref(), Some("2 lines"));
        assert_eq!(warning("a\rb\r\nc", &p, false).as_deref(), Some("3 lines"));
        // Con marcas de pegado no se ejecuta linea por linea: en "auto" no pregunta.
        assert_eq!(warning("a\nb\n", &p, true), None);
        // Una sola linea con su salto final no es "varias".
        assert_eq!(warning("ls -la\r\n", &p, false), None);
        p.warn_multiline = WarnLines::Always;
        assert!(warning("a\nb", &p, true).is_some());
        p = Paste { warn_dangerous: true, warn_bytes: 10, ..Default::default() };
        assert_eq!(warning("sudo systemctl restart nginx", &p, true).as_deref(), Some("28 bytes, contains \"sudo\""));
        for risky in ["rm -rf /tmp/x", "ls; rm -f a", "conf t\n interface Gi0/1\n shutdown", "reload in 5", "write erase", "erase startup-config", "Remove-Item C:\\x -Recurse -Force", "dd if=/dev/zero of=/dev/sda", "x && sudo su"] {
            assert!(warning(risky, &Paste { warn_dangerous: true, ..Default::default() }, true).is_some(), "{risky}");
        }
        for fine in ["su casa es grande", "git status", "Please reload the page", "rm file.txt", "no shutdown"] {
            assert_eq!(warning(fine, &Paste { warn_dangerous: true, ..Default::default() }, true), None, "{fine}");
        }
        let p = Paste { warn_regex: r"prod|10\.1\.".into(), ..Default::default() };
        assert_eq!(warning("ssh 10.1.2.3", &p, true).as_deref(), Some("matches \"10.1.\""));
    }

    #[test]
    fn prepare_trims_and_strips() {
        let p = Paste { trim_final_newline: true, strip_controls: true, ..Default::default() };
        assert_eq!(prepare("echo hi\x07\x1b[31m\u{9b}\r\n\r\n", &p), "echo hi[31m");
        assert_eq!(prepare("a\tb\r\nc\n", &p), "a\tb\r\nc");
        // El pegado entre marcas sigue sin dejar pasar ESC (input.rs), con o sin esto.
        assert_eq!(input::paste("a\x1b[201~b", true), b"\x1b[200~a[201~b\x1b[201~");
    }
}
