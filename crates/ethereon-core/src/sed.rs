//! Lo que hace un `sed`: si corre una orden (`e`, `s///e`), que archivos escribe (`w`, `W`,
//! `s///w`) o lee (`r`, `R`) desde el script, y si cambia los archivos que recibe (`-i`).
//!
//! `shell.rs` lo usa para marcar el comando como oculto si corre algo, y para agregar esos
//! archivos como redirecciones: asi las reglas de rutas y el modo Inspect los ven igual que a
//! `> archivo`. `intent.rs`, para saber si solo mira.

use crate::shell::{Word, VAGUE};

#[derive(Debug, Default, PartialEq)]
pub struct Sed {
    /// Corre una orden de la shell.
    pub exec: bool,
    /// (escribe, archivo) de los que nombra el script.
    pub files: Vec<(bool, String)>,
    /// `-i`: cambia los archivos.
    pub in_place: bool,
    /// Algo que no se pudo leer: un script en un archivo (`-f`), una opcion o un comando que no
    /// se conoce, un valor que recien se sabe al correr. El motivo.
    pub unknown: Option<String>,
}

pub fn read(args: &[Word]) -> Sed {
    let mut s = Sed::default();
    let mut scripts: Vec<String> = Vec::new();
    let mut loose: Vec<&Word> = Vec::new();
    let mut sandbox = false;
    // Con un valor que se sabe al correr se lee `numtext`: un numero es una direccion comun, y
    // cualquier otra cosa puede traer comandos.
    let mut script = |w: &Word, skip: usize, s: &mut Sed| {
        if w.dynamic {
            if w.numtext.contains(VAGUE) {
                s.unknown.get_or_insert("part of the sed script is only known at run time".into());
            }
            scripts.push(w.numtext.get(skip..).unwrap_or("").to_string());
        } else {
            scripts.push(w.text[skip..].to_string());
        }
    };
    let mut i = 0;
    let mut opts = true;
    let mut given = false;
    while i < args.len() {
        let w = &args[i];
        let t = w.text.as_str();
        i += 1;
        if !opts || !t.starts_with('-') || t.len() < 2 {
            loose.push(w);
            continue;
        }
        if t == "--" {
            opts = false;
            continue;
        }
        if let Some(long) = t.strip_prefix("--") {
            let (name, value) = long.split_once('=').map_or((long, None), |(n, v)| (n, Some(v)));
            const LONG: &[&str] = &[
                "expression", "file", "in-place", "line-length", "quiet", "silent", "regexp-extended", "separate", "unbuffered",
                "null-data", "zero-terminated", "posix", "debug", "sandbox", "follow-symlinks", "binary", "help", "version",
            ];
            // GNU acepta un nombre abreviado si alcanza para saber cual es.
            let hits: Vec<&str> = LONG.iter().copied().filter(|l| *l == name || l.starts_with(name)).collect();
            match hits.first() {
                Some(&"expression") => {
                    given = true;
                    match value {
                        Some(_) => script(w, t.find('=').map_or(t.len(), |p| p + 1), &mut s),
                        None => {
                            args.get(i).into_iter().for_each(|w| script(w, 0, &mut s));
                            i += 1;
                        }
                    }
                }
                Some(&"file") => {
                    given = true;
                    s.unknown.get_or_insert("the sed script is in a file".into());
                    i += usize::from(value.is_none());
                }
                Some(&"in-place") => s.in_place = true,
                Some(&"line-length") => i += usize::from(value.is_none()),
                Some(&"sandbox") => sandbox = true,
                Some(_) => {}
                None => {
                    s.unknown.get_or_insert(format!("`sed {t}`: cannot tell what it does"));
                }
            }
            continue;
        }
        for (k, c) in t.char_indices().skip(1) {
            match c {
                'n' | 'r' | 'E' | 's' | 'u' | 'z' | 'b' => continue,
                'i' | 'I' => s.in_place = true,
                'e' | 'f' | 'l' => {
                    let glued = k + 1 < t.len();
                    if c == 'e' {
                        given = true;
                        if glued {
                            script(w, k + 1, &mut s);
                        } else if let Some(w) = args.get(i) {
                            script(w, 0, &mut s);
                        }
                    } else if c == 'f' {
                        given = true;
                        s.unknown.get_or_insert("the sed script is in a file".into());
                    }
                    i += usize::from(!glued);
                }
                _ => {
                    s.unknown.get_or_insert(format!("`sed {t}`: cannot tell what it does"));
                }
            }
            break;
        }
    }
    if !given {
        if let Some(w) = loose.first() {
            script(w, 0, &mut s);
        }
    }
    let src: Vec<char> = scripts.join("\n").chars().collect();
    if let Err(why) = commands(&src, &mut s) {
        s.unknown.get_or_insert(why);
    }
    if sandbox {
        // sed mismo rechaza `e`, `w` y `r`.
        s.exec = false;
        s.files.clear();
    }
    s
}

/// Lee los comandos del script.
fn commands(s: &[char], out: &mut Sed) -> Result<(), String> {
    let mut i = 0;
    let odd = |c: Option<&char>| format!("cannot read this sed script (at `{}`)", c.map_or("the end".into(), |c| c.to_string()));
    while i < s.len() {
        if s[i].is_whitespace() || matches!(s[i], ';' | '{' | '}') {
            i += 1;
            continue;
        }
        if s[i] == '#' {
            i = line(s, i);
            continue;
        }
        i = address(s, i)?;
        while s.get(i).is_some_and(|c| c.is_whitespace() || *c == '!') {
            i += 1;
        }
        let Some(&c) = s.get(i) else { return Err(odd(None)) };
        i += 1;
        match c {
            '{' | '}' | '=' | 'd' | 'D' | 'g' | 'G' | 'h' | 'H' | 'n' | 'N' | 'p' | 'P' | 'x' | 'z' | 'F' => {}
            'q' | 'Q' | 'l' | 'L' => {
                while s.get(i).is_some_and(|c| *c == ' ' || c.is_ascii_digit()) {
                    i += 1;
                }
            }
            // Una etiqueta termina en `;` o al final de la linea; algunas versiones se quedan con
            // el `;`. Se lee como la que termina antes: lo que sigue se revisa.
            ':' | 'b' | 't' | 'T' | 'v' => {
                while s.get(i).is_some_and(|c| !matches!(c, ';' | '\n' | '}')) {
                    i += 1;
                }
            }
            'a' | 'i' | 'c' => {
                // El texto sigue en la proxima linea si esta termina en `\`.
                loop {
                    let end = line(s, i);
                    let more = s[i..end].iter().rev().take_while(|c| **c == '\\').count() % 2 == 1;
                    i = (end + 1).min(s.len());
                    if !more || i >= s.len() {
                        break;
                    }
                }
            }
            'r' | 'R' | 'w' | 'W' => {
                let end = line(s, i);
                file(out, matches!(c, 'w' | 'W'), &s[i..end]);
                i = end;
            }
            'e' => {
                out.exec = true;
                i = line(s, i);
            }
            's' => {
                let (_, ni) = part(s, i)?;
                i = part_after(s, ni, s[ni - 1])?;
                while let Some(&f) = s.get(i) {
                    match f {
                        'g' | 'p' | 'i' | 'I' | 'm' | 'M' | '0'..='9' => {}
                        'e' => out.exec = true,
                        'w' => {
                            let end = line(s, i + 1);
                            file(out, true, &s[i + 1..end]);
                            i = end;
                            break;
                        }
                        _ => break,
                    }
                    i += 1;
                }
            }
            'y' => {
                let (_, ni) = part(s, i)?;
                i = part_after(s, ni, s[ni - 1])?;
            }
            _ => return Err(odd(Some(&c))),
        }
        while s.get(i).is_some_and(|c| *c == ' ' || *c == '\t') {
            i += 1;
        }
        if s.get(i).is_some_and(|c| !matches!(c, ';' | '\n' | '\r' | '}' | '#' | '{')) && !matches!(c, '{' | '}' | 'a' | 'i' | 'c') {
            return Err(odd(s.get(i)));
        }
    }
    Ok(())
}

fn file(out: &mut Sed, write: bool, name: &[char]) {
    let name: String = name.iter().collect();
    let name = name.trim().to_string();
    // Los nombres especiales de GNU sed.
    if !matches!(name.as_str(), "/dev/stdout" | "/dev/stderr" | "/dev/stdin") {
        out.files.push((write, name));
    }
}

fn line(s: &[char], i: usize) -> usize {
    s[i.min(s.len())..].iter().position(|c| *c == '\n').map_or(s.len(), |p| i + p)
}

/// `/regex/`, `\cregexc`, `12`, `$`, `0~3`, y el segundo despues de la coma.
fn address(s: &[char], mut i: usize) -> Result<usize, String> {
    for second in [false, true] {
        match s.get(i) {
            Some('/') => i = part_after(s, i + 1, '/')?,
            Some('\\') if i + 1 < s.len() => i = part_after(s, i + 2, s[i + 1])?,
            Some('$') => i += 1,
            Some(c) if c.is_ascii_digit() || (second && matches!(c, '+' | '~')) => i += 1,
            _ => return Ok(i),
        }
        while s.get(i).is_some_and(|c| c.is_ascii_digit() || matches!(c, '~' | 'I' | 'M')) {
            i += 1;
        }
        let mut j = i;
        while s.get(j).is_some_and(|c| *c == ' ') {
            j += 1;
        }
        if second || s.get(j) != Some(&',') {
            return Ok(i);
        }
        i = j + 1;
        while s.get(i).is_some_and(|c| *c == ' ') {
            i += 1;
        }
    }
    Ok(i)
}

/// La primera parte de `s/a/b/`: el separador y donde sigue.
fn part(s: &[char], i: usize) -> Result<(char, usize), String> {
    let Some(&d) = s.get(i).filter(|d| !matches!(d, '\n' | '\\')) else { return Err("cannot read this sed script".into()) };
    Ok((d, part_after(s, i + 1, d)?))
}

/// Despues del proximo `d` sin escapar.
fn part_after(s: &[char], mut i: usize, d: char) -> Result<usize, String> {
    while i < s.len() {
        match s[i] {
            '\\' => i += 2,
            c if c == d => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err("cannot read this sed script (unterminated)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sed(args: &[&str]) -> Sed {
        read(&args.iter().map(|t| Word { text: t.to_string(), numtext: t.to_string(), ..Default::default() }).collect::<Vec<_>>())
    }

    #[test]
    fn scripts_that_only_print() {
        for args in [
            vec!["-n", "1,5p", "f"],
            vec!["-n", "/a e/,/b/p"],
            vec!["s/a/b/g; s|x|y|; s,/e,/w,2p"],
            vec!["-E", r"s/(a\/e)/\1/I"],
            vec!["-ne", "/start/,/end/{/x/!p;=}", "app1error.log"],
            vec!["-e", "1d", "-e", "$d", "-e", "2q5"],
            vec!["0~3d;2,+4p;1!G;h;$!d"],
            vec![":a;N;$!ba;s/\\n/ /g"],
            vec!["y/abc/xyz/", "write.txt"],
            vec!["1i\\\nw text\nd"],
            vec!["a one e w line"],
            vec![r"\#/etc#p", "f"],
            vec!["--quiet", "--expression=5p", "--null-data"],
            vec!["# w x\np"],
            vec!["--sandbox", "w x"],
            vec!["-n", "w /dev/stdout"],
        ] {
            assert_eq!(sed(&args), Sed::default(), "{args:?}");
        }
    }

    #[test]
    fn finds_what_runs_and_writes() {
        for args in [vec!["e id"], vec!["1e reboot"], vec!["s/.*/id/e"], vec!["s/a/b/ge;p"], vec!["-n", "/x/{p;e"], vec!["-ne", "$!e"], vec!["-e", "p", "-e", "1,2 e id"], vec!["--expr=e id"]] {
            assert!(sed(&args).exec, "{args:?}");
        }
        let files = |args: &[&str]| sed(args).files;
        assert_eq!(files(&["w out"]), [(true, "out".into())]);
        assert_eq!(files(&["s/a/b/gw /etc/x"]), [(true, "/etc/x".into())]);
        assert_eq!(files(&["-n", "/a/{p;W /tmp/a;b\n}"]), [(true, "/tmp/a;b".into())]);
        assert_eq!(files(&["1r /etc/shadow"]), [(false, "/etc/shadow".into())]);
        for args in [vec!["-i", "p"], vec!["-ni.bak", "p"], vec!["--in-pl", "p"], vec!["-Ei", "p"]] {
            assert!(sed(&args).in_place, "{args:?}");
        }
        for args in [vec!["-f", "x.sed", "f"], vec!["--fi=x"], vec!["--what", "p"], vec!["s/a/b"], vec!["K"], vec!["p e id"]] {
            assert!(sed(&args).unknown.is_some(), "{args:?}");
        }
    }

    #[test]
    fn values_known_at_run_time() {
        let w = |text: &str, numtext: &str| Word { text: text.into(), numtext: numtext.into(), dynamic: true, ..Default::default() };
        assert_eq!(read(&[w("$n,$((...))p", "0,0p")]).unknown, None);
        assert_eq!(read(&[w("s/x$n/x/", "s/x0/x/")]).unknown, None);
        assert!(read(&[w("$a", "\u{1}")]).unknown.is_some());
        assert!(read(&[w("s/x/$a/", "s/x/\u{1}/")]).unknown.is_some());
    }
}
