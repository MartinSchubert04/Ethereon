//! La vista previa del splash en settings: el splash de la config de ahora, armado en otro hilo con
//! el mismo codigo que una ventana nueva (`fetch::compose`), y su imagen, que sigue andando mientras
//! se le cambia el estilo.
//!
//! La imagen de una pestaña (live.rs) tiene el estilo fijo: con otro estilo es otra imagen, que
//! empieza de cero. Aca no sirve: al mover un deslizador un video volveria al principio en cada
//! paso. Por eso la fuente (`Play`: el archivo abierto o la animacion, y por donde va) queda afuera
//! de la imagen viva, y lo que se puede cambiar sin rehacerla (`Knobs`) se lee en cada cuadro:
//! estilo, velocidad, animar o no. Otro tamaño rehace la imagen viva, pero no la fuente.
//!
//! Nada de esto le cuenta a las ventanas: no avanza la lista de los grabados de athanor
//! (`splash-seen.txt`) ni cambia el archivo que eligio el proceso de una carpeta.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::fetch::{self, MediaPlan, Src, Want};
use super::live::{self, Frame, Live, Source};
use super::media::{self, Raw};
use super::style::{self, Img, Quantizer, Style};
use super::Peek;
use crate::config::sections::splash as cs;

/// Lo que se ve: los bytes del splash y el tamaño de la ventana que se muestra.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    pub bytes: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
    /// Por que no se ve nada, o por que una ventana nueva no lo mostraria.
    pub note: Option<String>,
}

/// Lo que queda de un pedido al otro (uno por cajon de settings).
#[derive(Default)]
pub struct State {
    peek: Peek,
    /// De una carpeta: la carpeta y el archivo que se muestra.
    folder: Option<(PathBuf, PathBuf)>,
    shown: Option<Shown>,
}

struct Shown {
    play_key: String,
    live_key: String,
    play: Arc<Mutex<Play>>,
    knobs: Arc<Mutex<Knobs>>,
    live: Arc<Live>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        live::retire(self.live.id);
    }
}

#[derive(Clone, PartialEq)]
struct Knobs {
    style: Style,
    animate: cs::Animate,
    fps: u16,
}

/// La fuente y por donde va.
struct Play {
    raw: Box<dyn Raw>,
    cur: Option<(Img, u32)>,
    /// El segundo cuadro, leido al abrir para saber si se mueve.
    ahead: Option<(Img, u32)>,
    still: bool,
    /// Dio la vuelta con `animate = "once"`.
    ended: bool,
    t: u32,
}

/// Cuanto dura un cuadro que no cambia.
const HOLD_MS: u32 = 250;

impl Play {
    fn new(mut raw: Box<dyn Raw>) -> Option<Self> {
        let cur = raw.next()?;
        let ahead = raw.next();
        let still = ahead.is_none();
        Some(Play { raw, cur: Some(cur), ahead, still, ended: false, t: 0 })
    }

    fn restart(&mut self) {
        self.ended = false;
        self.t = 0;
        if !self.still && self.raw.rewind() {
            self.cur = None;
            self.ahead = None;
        }
    }

    /// Deja en `cur` la imagen que toca y devuelve cuanto dura. None: no se pudo leer ninguna.
    fn step(&mut self, k: &Knobs) -> Option<u32> {
        if k.animate == cs::Animate::Always {
            self.ended = false;
        }
        if let Some((_, dur)) = &self.cur {
            if k.animate == cs::Animate::Off || self.ended {
                return Some(HOLD_MS);
            }
            if self.still {
                // Quieta: solo la mueven los efectos.
                self.t = self.t.wrapping_add(1);
                return Some(if k.style.animated() { 1000 / k.fps.max(1) as u32 } else { HOLD_MS });
            }
            if self.t == 0 {
                self.t = 1;
                return Some(*dur);
            }
        }
        let next = match self.ahead.take().or_else(|| self.raw.next()) {
            Some(x) => Some(x),
            None if k.animate == cs::Animate::Always || self.cur.is_none() => self.raw.rewind().then(|| self.raw.next()).flatten(),
            None => {
                self.ended = true;
                None
            }
        };
        if next.is_some() {
            self.cur = next;
        }
        self.t = self.t.wrapping_add(1).max(1);
        let dur = self.cur.as_ref()?.1;
        Some(if self.ended { HOLD_MS } else { dur })
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lo que corre en el hilo de la imagen: la fuente con las perillas de este momento.
struct Tuned {
    play: Arc<Mutex<Play>>,
    knobs: Arc<Mutex<Knobs>>,
    now: Knobs,
    q: Quantizer,
    cols: usize,
    rows: usize,
    com: bool,
}

impl Source for Tuned {
    fn next(&mut self) -> Option<(Frame, u32)> {
        if !self.com {
            media::com();
            self.com = true;
        }
        let k = lock(&self.knobs).clone();
        if k != self.now {
            self.q = Quantizer::new(&k.style);
            self.now = k;
        }
        let mut p = lock(&self.play);
        let dur = p.step(&self.now)?;
        let t = p.t;
        let img = &p.cur.as_ref()?.0;
        Some((style::render(img, self.cols, self.rows, &self.now.style, &self.q, t), dur))
    }
    fn rewind(&mut self) -> bool {
        false
    }
    fn repeats(&self) -> bool {
        false
    }
}

impl State {
    /// La imagen del plan: la que ya se ve, con las perillas nuevas, o una nueva.
    fn image(&mut self, m: &MediaPlan, max_cols: u16, max_rows: u16, replay: bool) -> Option<Arc<Live>> {
        let (bw, bh) = (m.width.min(max_cols).max(1), m.height.min(max_rows).max(1));
        // El archivo se decodifica a un tamaño redondeado para arriba: mover el ancho de a una
        // columna no lo abre de nuevo.
        let up = |cells: u16, px: usize| ((cells as usize * px).div_ceil(240) * 240) as u32;
        let dec = (up(bw, style::CW), up(bh, style::CH));
        let gen = fetch::gen_size(bw, bh, &m.style);
        let play_key = match &m.src {
            s if s.fills() => format!("{}|{gen:?}|{}", s.key(), m.fps),
            s => format!("{}|{dec:?}", s.key()),
        };
        let old = self.shown.as_ref().filter(|s| s.play_key == play_key);
        let play = match old {
            Some(s) => s.play.clone(),
            None => Arc::new(Mutex::new(Play::new(m.src.open(dec, gen, m.fps))?)),
        };
        // El tamaño sale de la forma de la imagen.
        let (cols, rows) = match (&m.src, lock(&play).cur.as_ref()) {
            (s, _) if s.fills() => (bw, bh),
            (_, Some((img, _))) => fetch::fit_cells(m.style.fit, (img.w, img.h), bw, bh),
            // Recien reiniciada, sin cuadro todavia: el que tenia.
            (_, None) => old.map(|s| (s.live.cols, s.live.rows)).unwrap_or((bw, bh)),
        };
        if replay {
            lock(&play).restart();
        }
        let knobs = Knobs { style: m.style.clone(), animate: m.animate, fps: m.fps };
        let live_key = format!("{play_key}|{cols}x{rows}");
        if let Some(s) = self.shown.as_ref().filter(|s| s.live_key == live_key) {
            s.live.set_speed(m.speed);
            let mut k = lock(&s.knobs);
            if *k != knobs || replay {
                *k = knobs;
                drop(k);
                s.live.refresh();
            }
            return Some(s.live.clone());
        }
        let q = Quantizer::new(&knobs.style);
        let shared = Arc::new(Mutex::new(knobs.clone()));
        let src = Tuned { play: play.clone(), knobs: shared.clone(), now: knobs, q, cols: cols as usize, rows: rows as usize, com: false };
        let live = live::create(cols, rows, m.speed, Box::new(src))?;
        self.shown = Some(Shown { play_key, live_key, play, knobs: shared, live: live.clone() });
        // Se muestra con su primer cuadro, asi al reemplazar a la de antes no deja un hueco.
        live.ready(Duration::from_secs(2)).then_some(live)
    }

    /// Arma el splash de `w`. `replay`: desde el principio, como otra ventana nueva (el siguiente
    /// grabado de athanor, otro archivo de la carpeta).
    pub fn shoot(&mut self, w: &Want, replay: bool) -> Shot {
        let preset = fetch::chosen(&w.cfg);
        let mut shot = Shot { cols: w.cols, rows: w.rows, ..Default::default() };
        if preset == cs::Preset::Off {
            self.shown = None;
            shot.note = Some("No splash: a new window starts at the prompt. Pick a preset, an animation or an image.".into());
            return shot;
        }
        let athanor = preset == cs::Preset::Athanor;
        if athanor {
            shot.cols = w.cols.max(super::MIN_COLS as u16);
            shot.rows = w.rows.max(super::MIN_ROWS as u16);
        }
        let design = (preset == cs::Preset::Design).then(|| super::design::glance(&w.cfg, &w.pal));
        if let Some((min, _)) = design {
            (shot.cols, shot.rows) = (w.cols.max(min.0), w.rows.max(min.1));
        }
        let want = Want { cols: shot.cols, rows: shot.rows, ..w.clone() };
        let mut peek = std::mem::take(&mut self.peek);
        peek.next = replay;
        // Que imagen pidio el plan y si salio.
        let mut asked: Option<(Src, bool)> = None;
        let bytes = fetch::compose(&want, preset, Some(&mut peek), &mut |m, c, r| {
            let mut m = m.clone();
            if design.is_some() {
                // Puede tener varias imagenes: las mismas que una pestaña, sin estilos que ir probando.
                let l = fetch::media_live(&m, c, r).filter(|l| l.ready(Duration::from_secs(5)));
                asked = Some((m.src, l.is_some()));
                return l;
            }
            self.from_folder(&want, &mut m, replay);
            let l = self.image(&m, c, r, replay);
            asked = Some((m.src, l.is_some()));
            l
        });
        self.peek = peek;
        if asked.is_none() || design.is_some() {
            self.shown = None;
        }
        let file = w.cfg.splash_media.source.get().map(|s| s.trim()).filter(|s| !s.is_empty());
        let shader = design.is_some().then(super::anim::problem).flatten();
        shot.note = match (&asked, file) {
            _ if shader.is_some() => shader.map(|s| s.lines().next().unwrap_or("").to_string()),
            _ if design.is_some_and(|(_, splash)| !splash) => Some("This design has no splash of its own (only an overlay).".into()),
            _ if athanor && bytes.is_none() => Some("athanor's files were not found (~\\.config\\athanor).".into()),
            (Some((Src::File(f), false)), _) => Some(format!("Could not read {}.", f.display())),
            (None, Some(s)) if fetch::shows_media(&w.cfg, preset) => Some(format!("No image at {s}.")),
            _ if w.cfg.startup.splash == crate::config::sections::window::Splash::Off => Some("Splash is off in Startup & hotkey: new windows will not show it.".into()),
            _ if !fetch::wants(&w.cfg, &w.shell) => Some(format!("{} tabs do not show it: they are not in Shells.", w.shell.name)),
            _ if (shot.cols, shot.rows) != (w.cols, w.rows) => Some(format!("{} needs a window of {}×{} or more; this one is {}×{}, so it will not show.", if athanor { "athanor's splash" } else { "This design" }, shot.cols, shot.rows, w.cols, w.rows)),
            _ => None,
        };
        shot.bytes = bytes.unwrap_or_default();
        shot
    }

    /// Con una carpeta, el archivo que toca: el mismo entre cambios y el siguiente al repetir.
    fn from_folder(&mut self, w: &Want, m: &mut MediaPlan, replay: bool) {
        let Src::File(f) = &m.src else { return };
        let Some(dir) = w.cfg.splash_media.source.get().map(|s| fetch::expand_path(s)).filter(|d| d.is_dir()) else {
            self.folder = None;
            return;
        };
        let cur = self.folder.as_ref().filter(|(d, f)| *d == dir && f.is_file()).map(|(_, f)| f.clone()).unwrap_or_else(|| f.clone());
        let file = if replay {
            let files = media::folder(&dir);
            let i = files.iter().position(|x| *x == cur).map(|i| i + 1).unwrap_or(0);
            files.get(i % files.len().max(1)).cloned().unwrap_or(cur)
        } else {
            cur
        };
        self.folder = Some((dir, file.clone()));
        m.src = Src::File(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Auto;
    use crate::config::Config;
    use std::time::Instant;

    fn want(cfg: Config) -> Want {
        let shell = crate::pty::resolve(&["cmd".to_string()]).unwrap();
        let look = crate::config::resolve_with(&Default::default(), cfg.clone()).style;
        Want::new(&cfg, &look, &shell, Some(&std::env::temp_dir()), 120, 30).unwrap()
    }

    fn pixels(l: &Live) -> (u64, Vec<u32>) {
        let c = l.current(Instant::now()).unwrap();
        let mut buf = Vec::new();
        (c.n, c.frame.unpack(&mut buf).to_vec())
    }

    /// Cuadros de un color que cuenta: 1, 2, 3...
    struct Steps(u32, u32);
    impl Raw for Steps {
        fn next(&mut self) -> Option<(Img, u32)> {
            if self.0 >= self.1 {
                return None;
            }
            self.0 += 1;
            Some((Img { w: 4, h: 4, px: vec![0xFF00_0000 | self.0; 16] }, 40))
        }
        fn rewind(&mut self) -> bool {
            self.0 = 0;
            true
        }
    }

    fn knobs(animate: cs::Animate) -> Knobs {
        let w = want(Config::default());
        let p = fetch::plan(&w.cfg, cs::Preset::Media, &w.pal);
        Knobs { style: p.media.unwrap().style, animate, fps: 30 }
    }

    fn played(p: &mut Play, k: &Knobs, n: usize) -> Vec<u32> {
        (0..n)
            .map(|_| {
                p.step(k).unwrap();
                p.cur.as_ref().unwrap().0.px[0] & 0xFF
            })
            .collect()
    }

    #[test]
    fn plays_once_always_or_not_at_all() {
        let mut p = Play::new(Box::new(Steps(0, 3))).unwrap();
        assert!(!p.still);
        assert_eq!(played(&mut p, &knobs(cs::Animate::Off), 3), [1, 1, 1]);
        assert_eq!(played(&mut p, &knobs(cs::Animate::Always), 5), [1, 2, 3, 1, 2]);
        assert_eq!(played(&mut p, &knobs(cs::Animate::Once), 3), [3, 3, 3]);
        p.restart();
        assert_eq!(played(&mut p, &knobs(cs::Animate::Once), 5), [1, 2, 3, 3, 3]);
        let mut p = Play::new(Box::new(Steps(0, 1))).unwrap();
        assert!(p.still);
        assert_eq!(played(&mut p, &knobs(cs::Animate::Always), 3), [1, 1, 1]);
    }

    /// Cambiar el estilo no cambia la imagen viva ni vuelve al principio; el tamaño si la cambia.
    #[test]
    fn restyles_in_place() {
        let mut cfg = Config::default();
        cfg.splash.preset = cs::Preset::Media;
        cfg.splash.shells = Vec::new();
        cfg.splash_media.generator = Auto::Set(cs::Generator::Plasma);
        let mut st = State::default();
        let a = st.shoot(&want(cfg.clone()), false);
        assert!(a.note.is_none() && !a.bytes.is_empty(), "{a:?}");
        let live = st.shown.as_ref().unwrap().live.clone();
        let (n0, before) = pixels(&live);

        cfg.splash_media.invert = true;
        cfg.splash_media.speed = 2.0;
        let b = st.shoot(&want(cfg.clone()), false);
        assert_eq!(a.bytes, b.bytes, "la misma imagen viva en el mismo lugar");
        // El cuadro viejo se ve hasta que llega el nuevo: nunca un hueco (`pixels` fallaria).
        let t0 = Instant::now();
        loop {
            let (n, px) = pixels(&live);
            if n > n0 && px != before {
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(lock(&st.shown.as_ref().unwrap().play).t > 1, "sigue por donde iba");

        cfg.splash_media.width = Auto::Set(20);
        let c = st.shoot(&want(cfg.clone()), false);
        assert_ne!(b.bytes, c.bytes);
        assert!(live::get(live.id).is_none(), "la de antes se suelta");

        cfg.splash_media.source = Auto::Set("C:/no/such/file.png".into());
        cfg.splash_media.generator = Auto::Preset;
        let d = st.shoot(&want(cfg), false);
        assert!(d.note.unwrap().contains("No image at"));
        assert!(st.shown.is_none());
    }

    #[test]
    fn says_why_there_is_nothing() {
        let mut st = State::default();
        let s = st.shoot(&want(Config::default()), false);
        assert!(s.bytes.is_empty() && s.note.unwrap().starts_with("No splash"));
        let mut cfg = Config::default();
        cfg.splash.preset = cs::Preset::Minimal;
        let s = st.shoot(&want(cfg), false);
        assert!(!s.bytes.is_empty());
        assert!(s.note.unwrap().starts_with("cmd tabs do not show it"));
    }
}
