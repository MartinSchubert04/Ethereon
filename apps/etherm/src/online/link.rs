//! El lado de la ventana: un hilo que habla con `etherm --online` por el pipe y deja quienes estan
//! en cover/people.rs. El hilo de la ventana solo anota lo que quiere (`sync`): nunca espera.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use etherm_online::Down;

use super::pipe::{self, Pipe};
use super::{want, State};
use crate::config::sections::online::Online;
use crate::cover::people::{self, Link};

/// Cada cuanto se mira el pipe.
const LOOK: Duration = Duration::from_millis(400);

#[derive(Default)]
struct Wish {
    on: bool,
    busy: bool,
    hide: Vec<String>,
    /// El hilo ya existe.
    running: bool,
    state: State,
    count: usize,
}

static WISH: Mutex<Wish> = Mutex::new(Wish { on: false, busy: false, hide: Vec::new(), running: false, state: State::Off, count: 0 });
static BELL: Condvar = Condvar::new();

fn lock() -> MutexGuard<'static, Wish> {
    WISH.lock().unwrap_or_else(|e| e.into_inner())
}

fn hidden(p: &Online) -> Vec<String> {
    p.hide.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()
}

/// Lo de ahora: la config y si en la ventana corre algo. Se llama en cada tick; con la opcion apagada
/// no crea nada.
pub fn sync(p: &Online, busy: bool) {
    let on = matches!(want(p), Ok(Some(_)));
    people::myself(p.look_index(), &etherm_online::clean_name(&p.name).unwrap_or_default());
    let mut w = lock();
    if !on && !w.running {
        return;
    }
    let hide = hidden(p);
    if (w.on, w.busy) == (on, busy) && w.hide == hide {
        return;
    }
    (w.on, w.busy, w.hide) = (on, busy, hide);
    if !w.running {
        w.running = std::thread::Builder::new().name("online-link".into()).stack_size(256 * 1024).spawn(work).is_ok();
    }
    BELL.notify_all();
}

/// Lo que dice settings.
pub fn status(p: &Online) -> String {
    match want(p) {
        Err(e) => format!("Not connected: {}", e.replacen(": ", ", ", 1)),
        Ok(None) => State::Off.say(0),
        Ok(Some(_)) => {
            let w = lock();
            // Recien prendida.
            let s = if w.state == State::Off { State::Trying } else { w.state };
            s.say(w.count)
        }
    }
}

fn set(state: State, count: usize) {
    let mut w = lock();
    (w.state, w.count) = (state, count);
}

fn work() {
    let mut fails = 0u32;
    loop {
        // Apagada: dormido hasta que se prenda.
        {
            let mut w = lock();
            while !w.on {
                w.state = State::Off;
                people::alone(Link::Off);
                w = BELL.wait(w).unwrap_or_else(|e| e.into_inner());
            }
        }
        match open() {
            Some(mut p) => {
                fails = 0;
                talk(&mut p);
            }
            None => fails += 1,
        }
        people::alone(Link::Trying);
        set(State::Trying, 0);
        // El proceso de la red no arranca: cada vez menos seguido.
        let wait = Duration::from_secs(2u64.saturating_pow(fails.min(8)).min(300));
        let w = lock();
        if w.on {
            drop(BELL.wait_timeout(w, wait));
        }
    }
}

/// El pipe; si no hay nadie, lanza el proceso y espera a que lo abra.
fn open() -> Option<Pipe> {
    let name = pipe::name();
    if let Some(p) = Pipe::dial(&name) {
        return Some(p);
    }
    let exe = std::env::current_exe().ok()?;
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--online").env_remove("ETHERM_STARTUP_TRACE");
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // Suelto de la carpeta de la ventana: no la deja tomada.
    if let Some(d) = std::env::var_os("SystemRoot") {
        cmd.current_dir(d);
    }
    cmd.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    cmd.spawn().ok()?;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(p) = Pipe::dial(&name) {
            return Some(p);
        }
    }
    None
}

fn talk(p: &mut Pipe) {
    let (mut said, mut last, mut hide) = (None, String::new(), Vec::new());
    loop {
        let (on, busy, now_hide) = {
            let w = lock();
            (w.on, w.busy, w.hide.clone())
        };
        if !on {
            return;
        }
        if said != Some(busy) {
            if !p.send(if busy { "busy" } else { "idle" }) {
                return;
            }
            said = Some(busy);
        }
        let Some(lines) = p.lines() else { return };
        // De varias listas juntas, la ultima.
        let news = lines.into_iter().next_back();
        if news.is_some() || hide != now_hide {
            last = news.unwrap_or(last);
            hide = now_hide;
            hear(&last, &hide);
        }
        let w = lock();
        if w.on && Some(w.busy) == said {
            drop(BELL.wait_timeout(w, LOOK));
        }
    }
}

/// Una linea del proceso de la red.
fn hear(line: &str, hide: &[String]) {
    if let Some(Down::People { me, people }) = line.strip_prefix("on ").and_then(Down::read) {
        let seen: Vec<_> = people.into_iter().filter(|p| p.slot == me || !hide.contains(&p.name.to_lowercase())).collect();
        people::show(&seen, me as usize);
        set(State::On, seen.len());
    } else if let Some(s) = State::parse(line).filter(|s| *s != State::On) {
        people::alone(Link::Trying);
        set(s, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_by_nickname_in_any_case() {
        let p = Online { hide: " Moss, ,old tom,".into(), ..Default::default() };
        assert_eq!(hidden(&p), ["moss", "old tom"]);
    }

    #[test]
    fn off_makes_nothing() {
        sync(&Online::default(), true);
        assert!(!lock().running);
        assert!(status(&Online::default()).starts_with("Off"));
        let half = Online { on: true, ..Default::default() };
        sync(&half, false);
        assert!(!lock().running, "sin direccion no hay hilo ni proceso");
        assert_eq!(status(&half), "Not connected: Server is empty, write the address your friend gave you");
    }
}
