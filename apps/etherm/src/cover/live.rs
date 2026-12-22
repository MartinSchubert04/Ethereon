//! Imagenes vivas: un video, un GIF o una animacion que sigue moviendose en la grilla mientras la
//! shell trabaja abajo.
//!
//! La grilla no cambia nunca: la imagen se escribe una vez como celdas de imagen (igual que un
//! Sixel, ver emu.rs) con un numero del rango `LIVE_BASE`, y lo que cambia es la textura detras de
//! ese numero. Asi la shell, ConPTY y el historial no se enteran: la imagen se desplaza con el
//! texto, pasa al historial y se borra con `Clear-Host` como cualquier otra, y no hay parpadeo.
//!
//! Cada imagen viva tiene un hilo que produce los cuadros (`Source`: decodificar y estilizar) y
//! los guarda comprimidos (`Packed`, RLE). Si la vuelta entera entra en `CACHE_BUDGET`, el hilo
//! termina despues de la primera vuelta y las siguientes salen de la memoria sin trabajo; si no
//! (o si la fuente no se repite, como las animaciones que dependen del tiempo), sigue produciendo
//! unos pocos cuadros por delante.
//!
//! El reloj de la animacion avanza solo mientras alguien la dibuja (`current`): con la imagen fuera
//! de la pantalla, la pestaña atras o la ventana minimizada no se dibuja, el reloj se queda quieto
//! y el hilo espera. Cuando vuelve a verse sigue desde donde estaba.
//!
//! El registro la guarda un rato (`KEEP`) despues de que la suelta la ultima grilla, por si vuelve
//! (el mismo tamaño de ventana, el cover que se rehace cada minuto), y despues la borra (`sweep`).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Los numeros de imagen desde aca son de imagenes vivas (emu.rs no los usa para Sixel).
pub const LIVE_BASE: u32 = 0xF0_0000;
/// Memoria para guardar la vuelta entera de una imagen (comprimida).
const CACHE_BUDGET: usize = 96 << 20;
/// Cuadros por delante cuando no se guarda la vuelta.
const AHEAD: usize = 6;
/// Sin dibujarse por este tiempo, el hilo deja de producir.
const IDLE: Duration = Duration::from_millis(1500);
/// En una grilla pero sin dibujarse nunca (el repuesto): el hilo adelanta por este tiempo y espera.
const UNSEEN: Duration = Duration::from_secs(10);
/// Cuanto queda guardada una que no esta en ninguna grilla, desde la ultima vez que se pidio.
const KEEP: Duration = Duration::from_secs(30);

/// Un cuadro en BGRA premultiplicado (0xAARRGGBB), del tamaño de las celdas (10x20 por celda).
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

impl Frame {
    pub fn new(w: u32, h: u32) -> Self {
        Self { w, h, px: vec![0; (w * h) as usize] }
    }
}

/// Lo que produce los cuadros, en el hilo de la imagen.
pub trait Source: Send {
    /// El proximo cuadro y cuantos ms dura. None: termino la vuelta.
    fn next(&mut self) -> Option<(Frame, u32)>;
    /// Vuelve al principio para otra vuelta (false si no se puede: se queda en el ultimo cuadro).
    fn rewind(&mut self) -> bool;
    /// Cada vuelta es igual a la anterior (se puede guardar). Las que dependen del tiempo, no.
    fn repeats(&self) -> bool {
        true
    }
    /// Una sola vuelta: al terminar se queda en el ultimo cuadro.
    fn once(&self) -> bool {
        false
    }
}

/// Un cuadro comprimido: corridas de pixeles iguales (los modos de simbolos y el fondo
/// transparente comprimen 5 a 20 veces), o crudo si no conviene.
pub struct Packed {
    pub w: u32,
    pub h: u32,
    data: PackedData,
}

enum PackedData {
    Raw(Vec<u32>),
    /// (cuantos, pixel).
    Runs(Vec<(u32, u32)>),
}

impl Packed {
    pub fn pack(f: Frame) -> Self {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for &p in &f.px {
            match runs.last_mut() {
                Some((n, q)) if *q == p => *n += 1,
                _ => {
                    // Mas de la mitad del tamaño crudo: no vale la pena.
                    if runs.len() * 2 > f.px.len() / 2 {
                        return Self { w: f.w, h: f.h, data: PackedData::Raw(f.px) };
                    }
                    runs.push((1, p));
                }
            }
        }
        Self { w: f.w, h: f.h, data: PackedData::Runs(runs) }
    }

    pub fn bytes(&self) -> usize {
        match &self.data {
            PackedData::Raw(v) => v.len() * 4,
            PackedData::Runs(r) => r.len() * 8,
        }
    }

    /// Los pixeles, en `out` (se reusa entre cuadros).
    pub fn unpack<'a>(&'a self, out: &'a mut Vec<u32>) -> &'a [u32] {
        match &self.data {
            PackedData::Raw(v) => v,
            PackedData::Runs(r) => {
                out.clear();
                out.reserve((self.w * self.h) as usize);
                for &(n, p) in r {
                    out.extend(std::iter::repeat_n(p, n as usize));
                }
                out
            }
        }
    }
}

struct Slot {
    frame: Arc<Packed>,
    dur: u32,
    /// Numero de cuadro, unico en la imagen (el renderer sube la textura cuando cambia).
    n: u64,
}

struct Inner {
    frames: VecDeque<Slot>,
    /// La vuelta entera esta en `frames` (se repite sin el hilo).
    complete: bool,
    /// No se guarda la vuelta: `frames` es una cola y se consume.
    streaming: bool,
    /// Una sola vuelta (ver `Source::once`).
    once: bool,
    /// Cambio el estilo (`refresh`): el cuadro que se ve sale apenas hay otro.
    hurry: bool,
    bytes: usize,
    next_n: u64,
    /// Posicion de la animacion (ms), el cuadro que se muestra y cuando empezo.
    clock: f64,
    idx: usize,
    shown_at: f64,
    /// Cuanto faltaba (ms) para el proximo cuadro la ultima vez que se miro.
    due: f64,
    last: Option<Instant>,
    seen: Option<Instant>,
}

pub struct Live {
    pub id: u32,
    pub cols: u16,
    pub rows: u16,
    /// Velocidad (1 = la del video), los bits de un f32.
    speed: AtomicU32,
    /// Cuantas veces se pidieron cuadros nuevos (`refresh`): los pedidos antes no sirven.
    epoch: AtomicU32,
    inner: Mutex<Inner>,
    cv: Condvar,
    dead: AtomicBool,
    /// El hilo la tiene en este momento (`Hold`): esa referencia no es de una grilla.
    working: AtomicBool,
    /// La ultima vez que se pidio.
    used: Mutex<Instant>,
}

/// La referencia del hilo. `working` se pone despues de tomarla y se saca antes de soltarla: en el
/// medio cuenta como de una grilla, que solo atrasa el borrado.
struct Hold(Arc<Live>);

impl Hold {
    fn new(l: Arc<Live>) -> Self {
        l.working.store(true, Ordering::Release);
        Self(l)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.working.store(false, Ordering::Release);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.dead.store(true, Ordering::Release);
        self.cv.notify_all();
    }
}

/// Lo que el renderer necesita del cuadro actual.
pub struct Current {
    pub n: u64,
    pub frame: Arc<Packed>,
    /// Cuanto falta para el proximo cuadro (None: no hay otro, la imagen esta quieta).
    pub next: Option<Duration>,
}

impl Live {
    fn touch(&self) {
        *self.used.lock().unwrap() = Instant::now();
    }

    fn unused(&self) -> Duration {
        self.used.lock().unwrap().elapsed()
    }

    /// La tiene alguien mas que el registro y su hilo (una grilla, la vista previa).
    fn held(self: &Arc<Self>) -> bool {
        Arc::strong_count(self) > 1 + self.working.load(Ordering::Acquire) as usize
    }

    /// Nadie la mira: el hilo no adelanta mas.
    fn idle(self: &Arc<Self>, seen: Option<Instant>) -> bool {
        match seen {
            Some(s) => s.elapsed() > IDLE,
            None => self.unused() > if self.held() { UNSEEN } else { IDLE },
        }
    }

    pub fn set_speed(&self, v: f32) {
        self.speed.store(v.to_bits(), Ordering::Relaxed);
    }

    /// La fuente cambio (otro estilo, o desde el principio): los cuadros que esperaban se tiran y el
    /// que se ve queda hasta que llega el primero nuevo. Solo para fuentes que no se repiten.
    pub fn refresh(&self) {
        let mut g = self.inner.lock().unwrap();
        self.epoch.fetch_add(1, Ordering::AcqRel);
        g.frames.truncate(1);
        g.hurry = true;
        self.cv.notify_all();
    }

    /// Espera el primer cuadro. false: la fuente no dio ninguno (o tardo mas que `max`).
    pub fn ready(&self, max: Duration) -> bool {
        let g = self.inner.lock().unwrap();
        let (g, _) = self.cv.wait_timeout_while(g, max, |g| g.frames.is_empty() && !g.complete).unwrap();
        !g.frames.is_empty()
    }

    /// El cuadro que toca ahora; avanza el reloj de la animacion (solo mientras se dibuja).
    pub fn current(&self, now: Instant) -> Option<Current> {
        let mut g = self.inner.lock().unwrap();
        let was_idle = g.seen.is_none_or(|s| now.duration_since(s) > IDLE / 2);
        g.seen = Some(now);
        if was_idle {
            self.cv.notify_all();
        }
        let dt = g.last.map(|l| now.saturating_duration_since(l).as_secs_f64() * 1000.0).unwrap_or(0.0);
        g.last = Some(now);
        if g.frames.is_empty() {
            return None;
        }
        // Mas de 100 ms sin dibujar y sin que le tocara cambiar (un cuadro puede durar segundos): la
        // pestaña estaba atras. El reloj nunca pasa del proximo cuadro.
        let speed = f32::from_bits(self.speed.load(Ordering::Relaxed));
        g.clock += dt.min(g.due.max(100.0)) * speed as f64;
        if g.hurry && (g.frames.len() >= 2 || g.complete) {
            g.hurry = false;
            if g.frames.len() >= 2 {
                g.frames.pop_front();
            }
            g.shown_at = g.clock;
            self.cv.notify_all();
        }
        loop {
            let dur = g.frames.get(g.idx).map(|s| s.dur).unwrap_or(0).max(1) as f64;
            if g.clock < g.shown_at + dur {
                break;
            }
            let next = g.idx + 1;
            if g.streaming {
                if g.frames.len() < 2 {
                    // El hilo viene atrasado: se queda en este cuadro, sin acumular atraso.
                    g.shown_at = g.clock - dur;
                    break;
                }
                g.frames.pop_front();
                self.cv.notify_all();
            } else if next >= g.frames.len() {
                if !g.complete || g.once {
                    g.shown_at = g.clock - dur;
                    break;
                }
                g.idx = 0;
            } else {
                g.idx = next;
            }
            g.shown_at += dur;
        }
        let one_still = g.complete && (g.frames.len() == 1 || g.once && g.idx + 1 == g.frames.len());
        let s = &g.frames[g.idx.min(g.frames.len() - 1)];
        let dur = s.dur.max(1) as f64;
        let left = if g.hurry { 4.0 } else { ((g.shown_at + dur - g.clock) / speed.max(0.01) as f64).max(1.0) };
        let (n, frame) = (s.n, s.frame.clone());
        g.due = if one_still { 0.0 } else { left };
        Some(Current { n, frame, next: (!one_still).then(|| Duration::from_micros((left * 1000.0) as u64)) })
    }
}

/// El hilo de la imagen: produce, guarda o encola, y espera.
fn work(live: Arc<Live>, mut src: Box<dyn Source>) {
    let (repeats, once) = (src.repeats(), src.once());
    {
        let mut g = live.inner.lock().unwrap();
        g.streaming = !repeats && !once;
        g.once = once;
    }
    // El hilo no mantiene viva la imagen: si nadie mas la tiene, termina.
    let weak = Arc::downgrade(&live);
    drop(live);
    loop {
        let Some(hold) = weak.upgrade().map(Hold::new) else { return };
        let live = &hold.0;
        if live.dead.load(Ordering::Acquire) {
            return;
        }
        // Esperar si hay suficientes por delante o si nadie la mira.
        {
            let g = live.inner.lock().unwrap();
            let idle = !g.frames.is_empty() && live.idle(g.seen);
            let full = g.streaming && g.frames.len() >= AHEAD;
            if idle || full {
                let _ = live.cv.wait_timeout(g, Duration::from_millis(500)).unwrap();
                continue;
            }
        }
        let epoch = live.epoch.load(Ordering::Acquire);
        let item = match src.next() {
            Some(f) => Some(f),
            None => {
                let mut g = live.inner.lock().unwrap();
                if !g.streaming {
                    // Primera vuelta entera guardada: ya no hace falta el hilo ni la fuente.
                    g.complete = true;
                    return;
                }
                drop(g);
                if !src.rewind() {
                    let mut g = live.inner.lock().unwrap();
                    g.complete = true;
                    g.streaming = false;
                    live.cv.notify_all();
                    return;
                }
                src.next()
            }
        };
        let Some((frame, dur)) = item else {
            live.inner.lock().unwrap().complete = true;
            live.cv.notify_all();
            return;
        };
        let packed = Packed::pack(frame);
        let mut g = live.inner.lock().unwrap();
        if live.epoch.load(Ordering::Acquire) != epoch {
            // Se hizo con el estilo de antes.
            continue;
        }
        g.bytes += packed.bytes();
        let n = g.next_n;
        g.next_n += 1;
        g.frames.push_back(Slot { frame: Arc::new(packed), dur: dur.max(1), n });
        live.cv.notify_all();
        if !g.streaming && g.bytes > CACHE_BUDGET {
            // No entra: se pasa a cola, desde el cuadro que se esta mostrando.
            let idx = g.idx;
            g.frames.drain(..idx);
            g.idx = 0;
            g.streaming = true;
            g.bytes = g.frames.iter().map(|s| s.frame.bytes()).sum();
        }
    }
}

struct Registry {
    by_id: HashMap<u32, Arc<Live>>,
    by_key: HashMap<String, u32>,
    /// Hay un hilo esperando para borrar (`sweep_later`).
    sweeping: bool,
}

/// Borra las que ya no estan en ninguna grilla y nadie pidio hace rato (y termina sus hilos).
fn sweep(r: &mut Registry) {
    let stale: Vec<u32> = r.by_id.iter().filter(|(_, l)| !l.held() && l.unused() > KEEP).map(|(id, _)| *id).collect();
    for id in stale {
        if let Some(l) = r.by_id.remove(&id) {
            l.dead.store(true, Ordering::Release);
            l.cv.notify_all();
        }
        r.by_key.retain(|_, v| *v != id);
    }
}

/// Una grilla solto imagenes: se borran cuando pase `KEEP`, aunque nadie pida otra.
pub fn sweep_later() {
    if std::mem::replace(&mut registry().lock().unwrap().sweeping, true) {
        return;
    }
    let started = std::thread::Builder::new().name("live-sweep".into()).spawn(|| loop {
        std::thread::sleep(Duration::from_secs(5));
        let mut r = registry().lock().unwrap();
        sweep(&mut r);
        if r.by_id.values().all(|l| l.held()) {
            r.sweeping = false;
            return;
        }
    });
    if started.is_err() {
        registry().lock().unwrap().sweeping = false;
    }
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry { by_id: HashMap::new(), by_key: HashMap::new(), sweeping: false }))
}

static NEXT: AtomicU32 = AtomicU32::new(LIVE_BASE);

/// La imagen viva para `key` (la misma fuente y estilo devuelve la misma, asi el cover que se
/// rehace cada minuto no crea otra); si no hay, la crea con `make` y arranca su hilo.
pub fn obtain(key: &str, cols: u16, rows: u16, speed: f32, make: impl FnOnce() -> Option<Box<dyn Source>>) -> Option<Arc<Live>> {
    let mut r = registry().lock().unwrap();
    if let Some(l) = known(&mut r, key) {
        return Some(l);
    }
    let live = add(&mut r, cols, rows, speed, make()?)?;
    r.by_key.insert(key.to_string(), live.id);
    Some(live)
}

/// Una imagen viva que no se comparte ni se guarda para despues (la de la vista previa): quien la
/// crea la suelta con `retire`.
pub fn create(cols: u16, rows: u16, speed: f32, src: Box<dyn Source>) -> Option<Arc<Live>> {
    add(&mut registry().lock().unwrap(), cols, rows, speed, src)
}

/// El registro la suelta: queda hasta que se vaya de las grillas que la tienen, sin hilo.
pub fn retire(id: u32) {
    let gone = {
        let mut r = registry().lock().unwrap();
        r.by_key.retain(|_, v| *v != id);
        r.by_id.remove(&id)
    };
    if let Some(l) = gone {
        l.dead.store(true, Ordering::Release);
        l.cv.notify_all();
    }
}

fn add(r: &mut Registry, cols: u16, rows: u16, speed: f32, src: Box<dyn Source>) -> Option<Arc<Live>> {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if id >= 0xFF_FFFF {
        return None;
    }
    let live = Arc::new(Live {
        id,
        cols,
        rows,
        speed: AtomicU32::new(speed.to_bits()),
        epoch: AtomicU32::new(0),
        inner: Mutex::new(Inner { frames: VecDeque::new(), complete: false, streaming: false, once: false, hurry: false, bytes: 0, next_n: 0, clock: 0.0, idx: 0, shown_at: 0.0, due: 0.0, last: None, seen: None }),
        cv: Condvar::new(),
        dead: AtomicBool::new(false),
        working: AtomicBool::new(false),
        used: Mutex::new(Instant::now()),
    });
    r.by_id.insert(id, live.clone());
    let l2 = live.clone();
    let _ = std::thread::Builder::new().name("live".into()).spawn(move || work(l2, src));
    Some(live)
}

/// La imagen viva que ya hay para `key`, si hay.
pub fn find(key: &str) -> Option<Arc<Live>> {
    known(&mut registry().lock().unwrap(), key)
}

fn known(r: &mut Registry, key: &str) -> Option<Arc<Live>> {
    let l = r.by_key.get(key).and_then(|id| r.by_id.get(id)).cloned();
    if let Some(l) = &l {
        l.touch();
    }
    sweep(r);
    l
}

/// La imagen viva con ese numero (para la secuencia que la pone en la grilla).
pub fn get(id: u32) -> Option<Arc<Live>> {
    registry().lock().unwrap().by_id.get(&id).cloned().inspect(|l| l.touch())
}

/// La secuencia que pone la imagen en la grilla desde el cursor (la entiende emu.rs; cualquier otra
/// terminal la ignora).
pub fn osc(id: u32) -> String {
    format!("\x1b]{OSC};live;{id}\x07")
}

pub const OSC: u32 = 9271;

/// Los numeros de las imagenes vivas que pone `bytes` (un cover ya armado).
pub fn ids_in(bytes: &[u8]) -> Vec<u32> {
    let head = b"\x1b]9271;live;";
    let at = bytes.windows(head.len()).enumerate().filter(|(_, w)| w == head).map(|(i, _)| i + 2);
    at.filter_map(|i| parse_osc(bytes[i..].split(|b| *b == 7).next()?)).collect()
}

/// La secuencia que dice cuantas columnas se corrio el cover de un diseño para quedar centrado (la
/// guarda emu.rs para el overlay; cualquier otra terminal la ignora).
pub fn shift_osc(cols: u16) -> String {
    format!("\x1b]{OSC};shift;{cols}\x07")
}

/// Si el OSC es el del corrimiento del cover: cuantas columnas.
pub fn parse_shift(osc: &[u8]) -> Option<u16> {
    let s = std::str::from_utf8(osc).ok()?;
    s.strip_prefix("9271;shift;")?.trim_end_matches('\x1b').parse().ok()
}

/// Si el OSC es el de una imagen viva: su numero.
pub fn parse_osc(osc: &[u8]) -> Option<u32> {
    let s = std::str::from_utf8(osc).ok()?;
    let rest = s.strip_prefix("9271;live;")?;
    let id: u32 = rest.trim_end_matches('\x1b').parse().ok()?;
    (id >= LIVE_BASE).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Count {
        n: u32,
        of: u32,
        dur: u32,
        repeats: bool,
    }

    impl Source for Count {
        fn next(&mut self) -> Option<(Frame, u32)> {
            if self.n >= self.of {
                return None;
            }
            self.n += 1;
            let mut f = Frame::new(10, 20);
            f.px.fill(self.n);
            Some((f, self.dur))
        }
        fn rewind(&mut self) -> bool {
            self.n = 0;
            true
        }
        fn repeats(&self) -> bool {
            self.repeats
        }
    }

    fn wait_for(l: &Live, f: impl Fn(&Inner) -> bool) {
        for _ in 0..400 {
            if f(&l.inner.lock().unwrap()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timeout");
    }

    fn px(c: &Current) -> u32 {
        let mut buf = Vec::new();
        c.frame.unpack(&mut buf)[0]
    }

    #[test]
    fn packs_and_unpacks() {
        let mut f = Frame::new(10, 20);
        f.px[5] = 7;
        let p = Packed::pack(Frame { w: 10, h: 20, px: f.px.clone() });
        assert!(p.bytes() < 200 * 4);
        let mut buf = Vec::new();
        assert_eq!(p.unpack(&mut buf), &f.px[..]);
        // Ruido: queda crudo.
        let noise = Frame { w: 10, h: 20, px: (0..200).collect() };
        let p = Packed::pack(noise);
        assert_eq!(p.bytes(), 800);
    }

    #[test]
    fn plays_and_loops_from_the_cache() {
        let l = obtain("test-loop", 1, 1, 1.0, || Some(Box::new(Count { n: 0, of: 3, dur: 100, repeats: true }))).unwrap();
        wait_for(&l, |g| g.complete);
        let t0 = Instant::now();
        let c = l.current(t0).unwrap();
        assert_eq!(px(&c), 1);
        assert!(c.next.unwrap() <= Duration::from_millis(100));
        // Cada llamada avanza como mucho 100 ms.
        let c = l.current(t0 + Duration::from_millis(100)).unwrap();
        assert_eq!(px(&c), 2);
        let c = l.current(t0 + Duration::from_millis(200)).unwrap();
        assert_eq!(px(&c), 3);
        let c = l.current(t0 + Duration::from_millis(300)).unwrap();
        assert_eq!(px(&c), 1, "vuelve al principio");
        // Una pausa larga no salta: sigue con el siguiente.
        let c = l.current(t0 + Duration::from_secs(60)).unwrap();
        assert_eq!(px(&c), 2);
    }

    #[test]
    fn streams_sources_that_do_not_repeat() {
        let l = obtain("test-stream", 1, 1, 1.0, || Some(Box::new(Count { n: 0, of: 1000, dur: 10, repeats: false }))).unwrap();
        wait_for(&l, |g| g.frames.len() >= AHEAD);
        let t0 = Instant::now();
        let first = px(&l.current(t0).unwrap());
        let mut t = t0;
        for _ in 0..20 {
            t += Duration::from_millis(10);
            let _ = l.current(t);
            std::thread::sleep(Duration::from_millis(2));
        }
        let later = px(&l.current(t).unwrap());
        assert!(later > first, "{later} > {first}");
        assert!(l.inner.lock().unwrap().frames.len() <= AHEAD + 1);
    }

    #[test]
    fn same_key_same_image() {
        let a = obtain("test-same", 1, 1, 1.0, || Some(Box::new(Count { n: 0, of: 1, dur: 10, repeats: true }))).unwrap();
        let b = obtain("test-same", 1, 1, 1.0, || panic!("no deberia crear otra")).unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(get(a.id).unwrap().id, a.id);
        assert_eq!(parse_osc(&osc(a.id).as_bytes()[2..osc(a.id).len() - 1]), Some(a.id));
    }

    /// Un cuadro largo (una imagen que espera su turno) dura lo suyo aunque no se dibuje en el medio,
    /// y con la pestaña atras el reloj no pasa del proximo.
    #[test]
    fn a_long_frame_ends_on_time() {
        struct Turns(u32);
        impl Source for Turns {
            fn next(&mut self) -> Option<(Frame, u32)> {
                self.0 += 1;
                let mut f = Frame::new(10, 20);
                f.px.fill(0xFF00_0000 | self.0);
                Some((f, 14_000))
            }
            fn rewind(&mut self) -> bool {
                true
            }
            fn repeats(&self) -> bool {
                false
            }
        }
        let l = create(1, 1, 1.0, Box::new(Turns(0))).unwrap();
        wait_for(&l, |g| g.frames.len() >= 3);
        let t = Instant::now();
        assert_eq!(px(&l.current(t).unwrap()) & 0xFF, 1);
        assert_eq!(px(&l.current(t + Duration::from_secs(13)).unwrap()) & 0xFF, 1);
        let c = l.current(t + Duration::from_millis(14_010)).unwrap();
        assert_eq!(px(&c) & 0xFF, 2);
        assert!(c.next.unwrap() > Duration::from_secs(13));
        assert_eq!(px(&l.current(t + Duration::from_secs(900)).unwrap()) & 0xFF, 3);
        retire(l.id);
    }

    fn long_ago(l: &Live, t: Duration) {
        *l.used.lock().unwrap() = Instant::now().checked_sub(t).unwrap();
    }

    /// La que solto la ultima grilla se borra, con el hilo esperando tambien; la que sigue en una, no.
    #[test]
    fn images_nobody_has_are_let_go() {
        for (key, repeats) in [("test-gone", true), ("test-gone-stream", false)] {
            let make = || Some(Box::new(Count { n: 0, of: 1000, dur: 10, repeats }) as Box<dyn Source>);
            let l = obtain(key, 1, 1, 1.0, make).unwrap();
            wait_for(&l, |g| if repeats { g.complete } else { g.frames.len() >= AHEAD });
            let id = l.id;
            long_ago(&l, KEEP * 2);
            find("nothing");
            assert!(registry().lock().unwrap().by_id.contains_key(&id), "esta en una grilla");
            let weak = Arc::downgrade(&l);
            drop(l);
            // Recien pedida: queda, aunque no este en ninguna.
            assert_eq!(find(key).unwrap().id, id);
            long_ago(&weak.upgrade().unwrap(), KEEP * 2);
            for _ in 0..200 {
                find("nothing");
                if weak.strong_count() == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(weak.strong_count(), 0, "{key}: tampoco la tiene el hilo");
            assert!(get(id).is_none() && find(key).is_none());
        }
    }

    /// Sin verse nunca, el hilo no decodifica la vuelta entera; al dibujarla sigue.
    #[test]
    fn an_unseen_image_stops_decoding() {
        struct Slow(u32);
        impl Source for Slow {
            fn next(&mut self) -> Option<(Frame, u32)> {
                std::thread::sleep(Duration::from_millis(2));
                self.0 += 1;
                (self.0 < 5000).then(|| (Frame::new(10, 20), 10))
            }
            fn rewind(&mut self) -> bool {
                false
            }
        }
        let l = create(1, 1, 1.0, Box::new(Slow(0))).unwrap();
        wait_for(&l, |g| g.frames.len() > 2);
        long_ago(&l, UNSEEN * 2);
        std::thread::sleep(Duration::from_millis(50));
        let n = l.inner.lock().unwrap().frames.len();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(l.inner.lock().unwrap().frames.len(), n);
        l.current(Instant::now());
        wait_for(&l, |g| g.frames.len() > n + 2);
        retire(l.id);
    }

    #[test]
    fn a_still_image_does_not_ask_for_frames() {
        let l = obtain("test-still", 1, 1, 1.0, || Some(Box::new(Count { n: 0, of: 1, dur: 10, repeats: true }))).unwrap();
        wait_for(&l, |g| g.complete);
        assert!(l.current(Instant::now()).unwrap().next.is_none());
    }
}
