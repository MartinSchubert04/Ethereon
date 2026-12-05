//! Teclas y mouse -> secuencias VT (lo que ConPTY traduce a eventos de consola para la shell).
//!
//! Las letras, numeros y simbolos llegan como caracteres (WM_CHAR, ya con la distribucion del
//! teclado, teclas muertas y AltGr resueltas); aca solo van las teclas que no son caracteres.

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    /// Parametro de modificadores de xterm: 1 + shift + 2*alt + 4*ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
    fn any(self) -> bool {
        self.shift || self.ctrl || self.alt
    }
}

pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_F1: u16 = 0x70;
pub const VK_F12: u16 = 0x7B;

/// Secuencia para una tecla que no es un caracter; `None` si la tecla se escribe por WM_CHAR.
pub fn key(vk: u16, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let csi_mod = |tail: &str| -> Vec<u8> { format!("\x1b[1;{}{}", m.param(), tail).into_bytes() };
    let tilde = |n: u8| -> Vec<u8> {
        if m.any() {
            format!("\x1b[{};{}~", n, m.param()).into_bytes()
        } else {
            format!("\x1b[{}~", n).into_bytes()
        }
    };
    let cursor = |c: &str| -> Vec<u8> {
        if m.any() {
            csi_mod(c)
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    Some(match vk {
        VK_UP => cursor("A"),
        VK_DOWN => cursor("B"),
        VK_RIGHT => cursor("C"),
        VK_LEFT => cursor("D"),
        VK_HOME => cursor("H"),
        VK_END => cursor("F"),
        VK_INSERT => tilde(2),
        VK_DELETE => tilde(3),
        VK_PRIOR => tilde(5),
        VK_NEXT => tilde(6),
        VK_F1..=VK_F12 => {
            let n = vk - VK_F1;
            if n < 4 {
                let c = ["P", "Q", "R", "S"][n as usize];
                if m.any() {
                    csi_mod(c)
                } else {
                    format!("\x1bO{c}").into_bytes()
                }
            } else {
                tilde([15, 17, 18, 19, 20, 21, 23, 24][(n - 4) as usize])
            }
        }
        // Shift+Enter manda Alt+Enter, como la accion que el usuario tiene en Windows Terminal:
        // PSReadLine lo toma como "linea nueva sin ejecutar".
        VK_RETURN => {
            if m.shift || m.alt {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        VK_TAB => {
            if m.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        VK_BACK => {
            let b: &[u8] = if m.ctrl { b"\x08" } else { b"\x7f" };
            if m.alt {
                [b"\x1b", b].concat()
            } else {
                b.to_vec()
            }
        }
        VK_ESCAPE => b"\x1b".to_vec(),
        VK_SPACE if m.ctrl => b"\x00".to_vec(),
        _ => return None,
    })
}

/// Reporte de mouse (SGR si la aplicacion lo pidio, si no el clasico X10).
/// `button`: 0 izquierdo, 1 medio, 2 derecho, 3 soltar (X10), 64/65 rueda; `motion` suma 32.
pub fn mouse(button: u8, col: usize, row: usize, press: bool, motion: bool, m: Mods, sgr: bool) -> Vec<u8> {
    let mut b = button as u32 + if motion { 32 } else { 0 };
    if m.shift {
        b += 4;
    }
    if m.alt {
        b += 8;
    }
    if m.ctrl {
        b += 16;
    }
    if sgr {
        format!("\x1b[<{};{};{}{}", b, col + 1, row + 1, if press { 'M' } else { 'm' }).into_bytes()
    } else {
        let b = if press { b } else { 3 + (b & !3) };
        let enc = |v: usize| (32 + v.min(222) + 1) as u8;
        vec![0x1b, b'[', b'M', (32 + b.min(223)) as u8, enc(col), enc(row)]
    }
}

/// Texto pegado: saltos de linea como Enter y, si la aplicacion lo pidio, entre marcas de pegado
/// (sin ESC adentro, asi un texto no puede cerrar las marcas y ejecutar algo).
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let t = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let t = t.replace('\x1b', "");
        format!("\x1b[200~{t}\x1b[201~").into_bytes()
    } else {
        t.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_and_modifiers() {
        let none = Mods::default();
        assert_eq!(key(VK_UP, none, false).unwrap(), b"\x1b[A");
        assert_eq!(key(VK_UP, none, true).unwrap(), b"\x1bOA");
        let ctrl = Mods { ctrl: true, ..none };
        assert_eq!(key(VK_RIGHT, ctrl, true).unwrap(), b"\x1b[1;5C");
        assert_eq!(key(VK_DELETE, ctrl, false).unwrap(), b"\x1b[3;5~");
        assert_eq!(key(VK_F1 + 4, none, false).unwrap(), b"\x1b[15~");
        assert_eq!(key(VK_BACK, ctrl, false).unwrap(), b"\x08");
        assert_eq!(key(VK_RETURN, Mods { shift: true, ..none }, false).unwrap(), b"\x1b\r");
        assert!(key(0x41, none, false).is_none());
    }

    #[test]
    fn mouse_sgr_and_paste() {
        assert_eq!(mouse(0, 4, 2, true, false, Mods::default(), true), b"\x1b[<0;5;3M");
        assert_eq!(mouse(64, 0, 0, true, false, Mods { ctrl: true, ..Default::default() }, true), b"\x1b[<80;1;1M");
        assert_eq!(paste("a\r\nb\x1b[201~", true), b"\x1b[200~a\rb[201~\x1b[201~");
    }
}
