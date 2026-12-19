//! Lo que suena en la PC, para los shaders de un overlay con `"audio": true` (design.rs, overlay.rs).
//!
//! Se escucha la salida por defecto de Windows (WASAPI en loopback), nunca el microfono. Las muestras
//! quedan en una vuelta de memoria de un instante (`Ring`) que solo lee `Ear`, que saca de ahi los
//! numeros que ve el shader (`Heard`): volumen, graves, medios, agudos, 64 bandas, la onda y los golpes.
//! Nada se guarda ni sale de aca.
//!
//! Un hilo por proceso, solo mientras un overlay lo lee (`Tap::wanted`: la pestaña a la vista). Con la
//! PC en silencio no se abre ninguna captura, se mira el medidor de la salida: una captura abierta
//! gasta y puede no dejar que la PC se duerma.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

use super::fx;

/// Muestras que se miran por cuadro (43 ms a 48 kHz).
const N: usize = 2048;
pub const BANDS: usize = 64;
pub const WAVE: usize = 256;
/// Lo que va de la banda mas grave a la mas aguda (Hz).
const LOW: f32 = 40.0;
const HIGH: f32 = 16_000.0;
/// Cuanto por debajo de lo mas fuerte se ve una banda (dB).
const RANGE: f32 = 42.0;
/// Mas bajo que esto es silencio.
const SILENCE: f32 = 1e-4;
/// Mas bajo que esto (RMS de un cuadro, -50 dBFS) no suena nada que valga para un diseño: siseo, el dither,
/// el ruido de fondo de un video en pausa o de un ventilador grabado (de -60 para abajo casi siempre). La
/// musica masterizada anda entre -20 y -9 dBFS: bajada 20 o 30 dB desde la app todavia pasa con margen.
/// Por debajo los numeros son 0, como en silencio, y no hay golpes.
const FLOOR: f32 = 0.003_162;
/// De `FLOOR` a 6 dB mas (-44 dBFS) los numeros pasan de 0 a lo que son, sin saltar.
const OPEN_DB: f32 = 6.0;
/// Un golpe sube al menos esto (x16 en potencia: +12 dB) sobre lo que venia sonando en cada banda grave...
const CLEAR: f32 = 16.0;
/// ...en al menos tantas bandas (un bombo ocupa 3 o 4; el ruido parejo casi nunca sube asi en dos a la vez)...
const CLEAR_BANDS: usize = 2;
/// ...y lo que venia sonando es la mediana del ultimo segundo: no la mueven los golpes mismos.
const BED: f64 = 1.0;
/// Sin que nadie lea por este tiempo, se deja de escuchar.
const IDLE: Duration = Duration::from_millis(1500);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// --- Capturar ---

/// Las ultimas `N` muestras, en mono.
struct Ring {
    buf: Vec<f32>,
    pos: usize,
    rate: f32,
    /// La ultima vez que llego algo: en silencio el loopback no manda nada.
    at: Option<Instant>,
}

impl Ring {
    fn push(&mut self, v: f32) {
        self.buf[self.pos] = v;
        self.pos = (self.pos + 1) % N;
    }

    /// En orden, la mas vieja primero. `false`: no hay nada sonando.
    fn copy(&self, out: &mut Vec<f32>) -> bool {
        out.clear();
        out.extend_from_slice(&self.buf[self.pos..]);
        out.extend_from_slice(&self.buf[..self.pos]);
        self.at.is_some_and(|t| t.elapsed() < Duration::from_millis(120))
    }
}

/// La escucha de todo el proceso (los paneles de Ethereon comparten una).
pub struct Tap {
    ring: Mutex<Ring>,
    wanted: Mutex<Instant>,
    cv: Condvar,
}

/// La escucha en curso, o una nueva. Termina cuando nadie la tiene.
pub fn tap() -> Arc<Tap> {
    static ONE: OnceLock<Mutex<Weak<Tap>>> = OnceLock::new();
    let mut one = lock(ONE.get_or_init(Default::default));
    if let Some(t) = one.upgrade() {
        return t;
    }
    let t = Arc::new(Tap { ring: Mutex::new(Ring { buf: vec![0.0; N], pos: 0, rate: 48_000.0, at: None }), wanted: Mutex::new(Instant::now()), cv: Condvar::new() });
    *one = Arc::downgrade(&t);
    let weak = one.clone();
    let _ = std::thread::Builder::new().name("audio".into()).spawn(move || {
        super::media::com();
        // Sin salida de audio, o si se desconecto: se prueba de nuevo cada tanto.
        while weak.strong_count() > 0 {
            if unsafe { listen(&weak) }.is_err() {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    });
    t
}

/// Una captura abierta.
struct Stream {
    client: IAudioClient,
    cap: IAudioCaptureClient,
    channels: usize,
    float: bool,
    /// Desde cuando es todo silencio.
    quiet: Instant,
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Stream {
    unsafe fn open(dev: &IMMDevice, tap: &Tap) -> Result<Self> {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = client.GetMixFormat()?;
        let f = fmt.read_unaligned();
        let r = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as *const _));
        r?;
        // La mezcla de Windows es float de 32 bits; de 16 por las dudas.
        let (bits, channels, rate) = (f.wBitsPerSample, f.nChannels as usize, f.nSamplesPerSec);
        if !matches!(bits, 16 | 32) || channels == 0 {
            return Err(fx::fail("unknown audio format"));
        }
        let cap = client.GetService()?;
        client.Start()?;
        lock(&tap.ring).rate = rate as f32;
        Ok(Self { client, cap, channels, float: bits == 32, quiet: Instant::now() })
    }

    /// Lo que llego desde la ultima vez.
    unsafe fn drain(&mut self, tap: &Tap) -> Result<()> {
        while self.cap.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
            self.cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            {
                let mut ring = lock(&tap.ring);
                for i in 0..frames as usize {
                    let mut v = 0.0;
                    if !silent {
                        for c in i * self.channels..(i + 1) * self.channels {
                            v += if self.float { (data as *const f32).add(c).read_unaligned() } else { (data as *const i16).add(c).read_unaligned() as f32 / 32768.0 };
                        }
                        v /= self.channels as f32;
                    }
                    if !v.is_finite() {
                        v = 0.0;
                    }
                    if v.abs() > SILENCE {
                        self.quiet = Instant::now();
                    }
                    ring.push(v);
                }
                ring.at = Some(Instant::now());
            }
            self.cap.ReleaseBuffer(frames)?;
        }
        Ok(())
    }
}

unsafe fn output(e: &IMMDeviceEnumerator) -> Result<(IMMDevice, String)> {
    let d = e.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let id = d.GetId()?;
    let name = id.to_string().unwrap_or_default();
    CoTaskMemFree(Some(id.0 as *const _));
    Ok((d, name))
}

/// Escucha la salida por defecto hasta que cambie por otra o nadie la quiera.
unsafe fn listen(weak: &Weak<Tap>) -> Result<()> {
    let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let (dev, id) = output(&e)?;
    let meter: IAudioMeterInformation = dev.Activate(CLSCTX_ALL, None)?;
    let mut stream: Option<Stream> = None;
    let mut checked = Instant::now();
    loop {
        let Some(tap) = weak.upgrade() else { return Ok(()) };
        {
            let w = lock(&tap.wanted);
            if w.elapsed() > IDLE {
                stream = None;
                let _ = tap.cv.wait_timeout(w, Duration::from_millis(500));
                continue;
            }
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if output(&e)?.1 != id {
                return Ok(());
            }
        }
        let nap = match &mut stream {
            None if meter.GetPeakValue()? > 0.0 => {
                stream = Some(Stream::open(&dev, &tap)?);
                10
            }
            None => 60,
            Some(s) => {
                s.drain(&tap)?;
                if s.quiet.elapsed() > Duration::from_secs(5) {
                    stream = None;
                }
                10
            }
        };
        drop(tap);
        std::thread::sleep(Duration::from_millis(nap));
    }
}

// --- Entender ---

/// Lo que ve el shader (`Audio`, `Beat`, `Spectrum` y `Wave` de common.hlsl).
#[derive(Clone, Copy)]
pub struct Heard {
    /// Volumen, graves, medios, agudos (0..1).
    pub levels: [f32; 4],
    /// 1 en el golpe y baja a 0, segundos desde el ultimo, cuantos hubo, 1 si suena algo (sobre `FLOOR`).
    pub beat: [f32; 4],
    pub bands: [f32; BANDS],
    pub wave: [f32; WAVE],
}

impl Default for Heard {
    fn default() -> Self {
        Self { levels: [0.0; 4], beat: [0.0, 99.0, 0.0, 0.0], bands: [0.0; BANDS], wave: [0.0; WAVE] }
    }
}

/// El analisis de un overlay: suaviza y se acuerda de lo fuerte que viene sonando.
pub struct Ear {
    out: Heard,
    buf: Vec<f32>,
    last: f64,
    /// Lo mas fuerte de hace poco: todo es respecto de eso, asi da igual el volumen de la musica.
    top_db: f32,
    top_rms: f32,
    /// Los graves del cuadro anterior y cuanto vienen creciendo, para los golpes.
    low: Vec<f32>,
    rises: VecDeque<f32>,
    /// La potencia de cada banda grave en el ultimo segundo (`BED`), con cuando: el fondo del que tiene
    /// que salir un golpe.
    bed: VecDeque<(f64, Vec<f32>)>,
    /// Para sacar la mediana de una banda sin pedir memoria en cada cuadro.
    col: Vec<f32>,
    beat_at: f64,
    beats: u32,
    heard_at: f64,
}

impl Default for Ear {
    fn default() -> Self {
        Self { out: Heard::default(), buf: Vec::with_capacity(N), last: 0.0, top_db: -90.0, top_rms: 0.0, low: Vec::new(), rises: Default::default(), bed: Default::default(), col: Vec::new(), beat_at: -99.0, beats: 0, heard_at: -99.0 }
    }
}

impl Ear {
    /// Lo que suena ahora.
    pub fn listen(&mut self, tap: &Tap, now: f64) -> &Heard {
        {
            let mut w = lock(&tap.wanted);
            let slept = w.elapsed() > IDLE;
            *w = Instant::now();
            if slept {
                tap.cv.notify_all();
            }
        }
        let mut buf = std::mem::take(&mut self.buf);
        let (on, rate) = {
            let r = lock(&tap.ring);
            (r.copy(&mut buf), r.rate)
        };
        if !on {
            buf.fill(0.0);
        }
        self.hear(&buf, rate, now);
        self.buf = buf;
        &self.out
    }

    /// Una cancion inventada (`--check-design`): bombo a 120 por minuto, platillo, bajo y un acorde.
    pub fn pretend(&mut self, now: f64) -> &Heard {
        const RATE: f64 = 48_000.0;
        let mut buf = std::mem::take(&mut self.buf);
        buf.clear();
        buf.extend((0..N).map(|i| song(now - (N - 1 - i) as f64 / RATE)));
        self.hear(&buf, RATE as f32, now);
        self.buf = buf;
        &self.out
    }

    fn hear(&mut self, s: &[f32], rate: f32, now: f64) {
        let dt = (now - self.last).clamp(0.001, 0.25) as f32;
        self.last = now;
        let rms = (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt();
        // Algo que mirar (el espectro) y algo que mostrar: el siseo bajo `FLOOR` se ve como silencio.
        let any = rms > SILENCE;
        let on = rms > FLOOR;
        let open = (20.0 * (rms / FLOOR).max(1e-6).log10() / OPEN_DB).clamp(0.0, 1.0);
        if on {
            self.heard_at = now;
        }
        // Sube enseguida, baja de a poco y llega a 0.
        let ease = |v: &mut f32, to: f32| {
            *v += (to - *v) * (1.0 - (-dt / if to > *v { 0.015 } else { 0.18 }).exp());
            if to == 0.0 && *v < 0.004 {
                *v = 0.0;
            }
        };

        let mag = if any { spectrum(s) } else { vec![0.0; N / 2] };
        let hz = rate / N as f32;
        let mut db = [-120.0f32; BANDS];
        for (i, d) in db.iter_mut().enumerate() {
            let edge = |i: f32| LOW * (HIGH / LOW).powf(i / BANDS as f32);
            let (a, b) = (edge(i as f32) / hz, edge(i as f32 + 1.0) / hz);
            let m = if b - a < 1.0 { at(&mag, (a + b) / 2.0) } else { mag[(a.ceil() as usize).min(N / 2 - 1)..(b.ceil() as usize).clamp(1, N / 2).max((a.ceil() as usize).min(N / 2 - 1) + 1)].iter().copied().fold(0.0, f32::max) };
            // La musica tiene menos energia cuanto mas aguda: 3 dB por octava para emparejar.
            *d = 20.0 * (m * ((a + b) / 2.0 * hz / 1000.0).sqrt()).max(1e-6).log10();
        }
        self.top_db = db.iter().copied().fold((self.top_db - 2.0 * dt).max(-60.0), f32::max);
        self.top_rms = (self.top_rms * (-dt / 12.0).exp()).max(rms).max(0.001);
        for (v, d) in self.out.bands.iter_mut().zip(db) {
            ease(v, ((d - self.top_db) / RANGE + 1.0).clamp(0.0, 1.0) * open);
        }
        let mean = |lo: f32, hi: f32| {
            let i = |f: f32| ((f / LOW).ln() / (HIGH / LOW).ln() * BANDS as f32).round() as usize;
            let b = &self.out.bands[i(lo)..i(hi)];
            b.iter().sum::<f32>() / b.len() as f32
        };
        let parts = [mean(LOW, 160.0), mean(160.0, 2000.0), mean(2000.0, HIGH)];
        ease(&mut self.out.levels[0], rms / self.top_rms * open);
        self.out.levels[1..].copy_from_slice(&parts);

        // Un golpe: los graves crecen mucho mas de lo que venian creciendo, y salen bien por encima de lo
        // que venia sonando en cada banda. Lo primero solo, con un ruido parejo, se cumple dos veces por
        // segundo al azar (el umbral se adapta a lo que haya, aunque sea siseo); lo segundo casi nunca.
        let low: Vec<f32> = mag[1..((170.0 / hz) as usize).clamp(2, N / 2)].to_vec();
        let rise: f32 = low.iter().zip(self.low.iter().chain(std::iter::repeat(&0.0))).map(|(a, b)| (a - b).max(0.0)).sum();
        let power: Vec<f32> = low.iter().map(|m| m * m).collect();
        self.low = low;
        let clear = self.clear(&power, now);
        let n = self.rises.len().max(1) as f32;
        let avg = self.rises.iter().sum::<f32>() / n;
        let dev = (self.rises.iter().map(|r| (r - avg).powi(2)).sum::<f32>() / n).sqrt();
        let most = self.rises.iter().copied().fold(0.0, f32::max);
        if on && clear && rise > avg + 1.4 * dev && rise > most * 0.35 && rise > rms * 0.1 && now - self.beat_at > 0.26 {
            self.beat_at = now;
            self.beats = self.beats.wrapping_add(1);
        }
        self.rises.push_back(rise);
        if self.rises.len() > 60 {
            self.rises.pop_front();
        }
        self.bed.push_back((now, power));
        let since = (now - self.beat_at).clamp(0.0, 99.0) as f32;
        self.out.beat = [if since < 98.0 { (-since / 0.14).exp() } else { 0.0 }, since, self.beats as f32, (now - self.heard_at < 0.6) as u32 as f32];

        // La onda arranca siempre en una subida por el cero, asi no tiembla.
        const STEP: usize = 4;
        let room = s.len().saturating_sub(WAVE * STEP);
        let from = (1..room).rev().find(|&i| s[i - 1] <= 0.0 && s[i] > 0.0).unwrap_or(room);
        let top = s.iter().fold(self.top_rms * 2.0, |m, v| m.max(v.abs()));
        for (i, w) in self.out.wave.iter_mut().enumerate() {
            *w = s.get(from + i * STEP).copied().unwrap_or(0.0) / top * open;
        }
    }

    /// Si los graves de ahora (`power`, por banda) salen `CLEAR` veces por encima de la mediana del
    /// ultimo segundo en `CLEAR_BANDS` bandas. Con menos de 4 cuadros de historia no se sabe: no.
    fn clear(&mut self, power: &[f32], now: f64) -> bool {
        // Otra salida de audio con otra frecuencia: otras bandas, la historia no sirve.
        if self.bed.front().is_some_and(|(_, p)| p.len() != power.len()) {
            self.bed.clear();
        }
        while self.bed.front().is_some_and(|(t, _)| now - t >= BED) || self.bed.len() > 255 {
            self.bed.pop_front();
        }
        if self.bed.len() < 4 {
            return false;
        }
        let mut over = 0;
        for (i, p) in power.iter().enumerate() {
            self.col.clear();
            self.col.extend(self.bed.iter().map(|(_, b)| b[i]));
            let mid = self.col.len() / 2;
            let median = *self.col.select_nth_unstable_by(mid, f32::total_cmp).1;
            over += (*p > CLEAR * median) as usize;
        }
        over >= CLEAR_BANDS.min(power.len())
    }
}

fn at(m: &[f32], i: f32) -> f32 {
    let (k, f) = (i as usize, i.fract());
    let g = |k: usize| m.get(k).copied().unwrap_or(0.0);
    g(k) * (1.0 - f) + g(k + 1) * f
}

/// La ventana de Hann y los giros de cada etapa de la FFT. Son siempre los mismos: se calculan una vez
/// por proceso y no en cada cuadro de cada overlay (~4000 senos y cosenos por cuadro).
struct Tables {
    hann: Vec<f32>,
    /// Por etapa (largo 2, 4, ... N): (coseno, seno) de cada giro.
    turns: Vec<Vec<(f32, f32)>>,
}

fn tables() -> &'static Tables {
    use std::f32::consts::PI;
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let hann = (0..N).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / N as f32).cos()).collect();
        let mut turns = Vec::new();
        let mut len = 2;
        while len <= N {
            turns.push((0..len / 2).map(|k| (-2.0 * PI * k as f32 / len as f32).sin_cos()).map(|(s, c)| (c, s)).collect());
            len *= 2;
        }
        Tables { hann, turns }
    })
}

/// La amplitud de cada frecuencia de `N` muestras (1: una senoidal a todo volumen).
fn spectrum(s: &[f32]) -> Vec<f32> {
    debug_assert_eq!(s.len(), N);
    let tb = tables();
    let bits = N.trailing_zeros();
    let mut v = vec![(0.0f32, 0.0f32); N];
    for (i, (x, w)) in s.iter().zip(&tb.hann).enumerate().take(N) {
        // Ventana de Hann.
        v[(i as u32).reverse_bits() as usize >> (32 - bits)].0 = x * w;
    }
    let mut len = 2;
    for turns in &tb.turns {
        for part in v.chunks_exact_mut(len) {
            let (a, b) = part.split_at_mut(len / 2);
            for ((x, y), (c, s)) in a.iter_mut().zip(b).zip(turns) {
                let t = (y.0 * c - y.1 * s, y.0 * s + y.1 * c);
                *y = (x.0 - t.0, x.1 - t.1);
                *x = (x.0 + t.0, x.1 + t.1);
            }
        }
        len *= 2;
    }
    v[..N / 2].iter().map(|(a, b)| (a * a + b * b).sqrt() * 4.0 / N as f32).collect()
}

fn song(t: f64) -> f32 {
    if t < 0.0 {
        return 0.0;
    }
    let tone = |f: f64, t: f64| (std::f64::consts::TAU * f * t).sin();
    let (beat, off) = (t % 0.5, (t + 0.25) % 0.5);
    let kick = (-beat * 14.0).exp() * tone(52.0, beat) * 0.8;
    let hiss = fx_noise((t * 48_000.0) as u32) * (-off * 40.0).exp() * 0.12;
    let root = [110.0, 87.31, 130.81, 98.0][(t / 2.0) as usize % 4];
    let chord: f64 = [2.0, 3.0, 4.0, 5.0, 8.0].iter().enumerate().map(|(i, m)| tone(root * m, t) * 0.05 * (0.6 + 0.4 * tone(0.4 + 0.13 * i as f64, t))).sum();
    (kick + hiss + tone(root, t) * 0.1 + chord) as f32
}

fn fx_noise(x: u32) -> f64 {
    let x = (x ^ x >> 15).wrapping_mul(0x2c1b_3c6d);
    (x ^ x >> 12).wrapping_mul(0x297a_2d39) as f64 / u32::MAX as f64 * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f32, amp: f32) -> Vec<f32> {
        (0..N).map(|i| (std::f32::consts::TAU * f * i as f32 / 48_000.0).sin() * amp).collect()
    }

    #[test]
    fn measures_a_tone() {
        let m = spectrum(&sine(1000.0, 0.5));
        let (i, v) = m.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        assert!((i as f32 * 48_000.0 / N as f32 - 1000.0).abs() < 24.0, "{i}");
        assert!((v - 0.5).abs() < 0.08, "{v}");
    }

    /// Cada tono prende su banda, suene fuerte o bajo.
    #[test]
    fn finds_the_band_at_any_volume() {
        for (f, amp) in [(60.0, 0.5), (440.0, 0.5), (440.0, 0.01), (8000.0, 0.2)] {
            let mut e = Ear::default();
            for i in 0..10 {
                e.hear(&sine(f, amp), 48_000.0, i as f64 / 30.0);
            }
            let (i, v) = e.out.bands.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            let want = (f / LOW).ln() / (HIGH / LOW).ln() * BANDS as f32;
            assert!((i as f32 + 0.5 - want).abs() < 3.0 && v > 0.9, "{f} Hz: band {i}, {v}");
            assert!(e.out.levels[0] > 0.9 && e.out.beat[3] == 1.0);
        }
    }

    #[test]
    fn counts_the_beats() {
        let mut e = Ear::default();
        for i in 0..=300 {
            e.pretend(i as f64 / 30.0);
        }
        // 10 segundos a 120 por minuto.
        assert!((18..=22).contains(&e.beats), "{}", e.beats);
        assert!(e.out.wave.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn silence_is_still() {
        let mut e = Ear::default();
        for i in 0..60 {
            e.pretend(i as f64 / 30.0);
        }
        for i in 60..150 {
            e.hear(&[0.0; N], 48_000.0, i as f64 / 30.0);
        }
        let o = &e.out;
        assert!(o.levels.iter().chain(&o.bands).all(|v| *v == 0.0) && o.beat[3] == 0.0 && o.wave.iter().all(|v| *v == 0.0));
    }

    // --- Golpes de verdad y de mentira ---

    const RATE: f64 = 48_000.0;

    fn db(x: f32) -> f32 {
        10f32.powf(x / 20.0)
    }

    /// `v` llevado a ese RMS.
    fn at_rms(mut v: Vec<f32>, rms: f32) -> Vec<f32> {
        let now = (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        v.iter_mut().for_each(|x| *x *= rms / now);
        v
    }

    /// Ruido parejo de semilla fija: blanco, o rosa (-3 dB por octava, el filtro de Paul Kellet).
    fn noise(secs: f64, rms: f32, pink: bool) -> Vec<f32> {
        let mut x = 0x9E37_79B9u32;
        let mut uni = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x as f32 + 1.0) / (u32::MAX as f32 + 2.0)
        };
        let mut b = [0.0f32; 7];
        let v = (0..(secs * RATE) as usize)
            .map(|_| {
                let w = (-2.0 * uni().ln()).sqrt() * (std::f32::consts::TAU * uni()).cos();
                if !pink {
                    return w;
                }
                b[0] = 0.99886 * b[0] + w * 0.055_517_9;
                b[1] = 0.99332 * b[1] + w * 0.075_075_9;
                b[2] = 0.969 * b[2] + w * 0.153_852;
                b[3] = 0.8665 * b[3] + w * 0.310_485_6;
                b[4] = 0.55 * b[4] + w * 0.532_952_2;
                b[5] = -0.7616 * b[5] - w * 0.016_898;
                let p = b[..6].iter().sum::<f32>() + b[6] + w * 0.5362;
                b[6] = w * 0.115_926;
                p
            })
            .collect();
        at_rms(v, rms)
    }

    /// Un bombo (52 Hz que se apaga) cada medio segundo, desde 0.
    fn kicks(secs: f64, rms: f32) -> Vec<f32> {
        let v = (0..(secs * RATE) as usize)
            .map(|i| {
                let b = (i as f64 / RATE) % 0.5;
                ((-b * 14.0).exp() * (std::f64::consts::TAU * 52.0 * b).sin()) as f32
            })
            .collect();
        at_rms(v, rms)
    }

    fn mix(a: Vec<f32>, b: &[f32]) -> Vec<f32> {
        a.iter().zip(b).map(|(a, b)| a + b).collect()
    }

    /// Los golpes de un `Ear` que mira `sig` `fps` veces por segundo (cada vez, las ultimas `N` muestras).
    fn beats(sig: &[f32], fps: f64) -> Vec<f64> {
        let mut e = Ear::default();
        let mut out = Vec::new();
        for k in 0.. {
            let now = N as f64 / RATE + k as f64 / fps;
            let end = (now * RATE) as usize;
            if end > sig.len() {
                break;
            }
            let before = e.beats;
            e.hear(&sig[end - N..end], RATE as f32, now);
            if e.beats != before {
                out.push(now);
            }
        }
        out
    }

    /// Cuantos bombos (uno cada medio segundo, desde 0) se oyeron en sus primeros 0,1 s, y cuantos golpes
    /// cayeron en otro lado.
    fn on_the_kicks(b: &[f64], secs: f64) -> (usize, usize, usize) {
        let kicks: Vec<f64> = (0..).map(|i| i as f64 * 0.5).take_while(|t| t + 0.1 < secs).collect();
        let hit = kicks.iter().filter(|&&t| b.iter().any(|&x| x >= t && x < t + 0.1)).count();
        (hit, kicks.len(), b.len() - hit)
    }

    /// Un ruido parejo (un ventilador, siseo, el fondo de un video en pausa) nunca golpea, ni siquiera
    /// por encima del piso. Antes golpeaba unas 2 veces por segundo a cualquier volumen.
    #[test]
    fn steady_noise_never_beats() {
        for pink in [false, true] {
            for level in [-80.0, -60.0, -45.0, -30.0] {
                let sig = noise(15.0, db(level), pink);
                for fps in [30.0, 60.0] {
                    let b = beats(&sig, fps);
                    eprintln!("{} {level} dBFS, {fps} fps: {} beats", if pink { "pink" } else { "white" }, b.len());
                    assert!(b.is_empty(), "{} {level} dBFS {fps} fps: {b:?}", if pink { "pink" } else { "white" });
                }
            }
        }
        assert!(beats(&vec![0.0; 15 * RATE as usize], 30.0).is_empty());
    }

    /// Bajo el piso es como no oir nada: ni niveles, ni bandas, ni onda, ni `Beat.w`.
    #[test]
    fn hiss_looks_like_silence() {
        for level in [-80.0, -60.0] {
            let sig = noise(3.0, db(level), true);
            let mut e = Ear::default();
            for k in 0..60 {
                let end = N + k * 1600;
                e.hear(&sig[end - N..end], RATE as f32, end as f64 / RATE);
            }
            let o = &e.out;
            assert!(o.levels.iter().chain(&o.bands).chain(&o.wave).all(|v| *v == 0.0) && o.beat[3] == 0.0, "{level} dBFS");
        }
    }

    /// Un bombo a 120 por minuto golpea en cada bombo, fuerte o bajo, solo o sobre ruido o un bajo que
    /// no para, y nunca dos veces por bombo. El primero puede faltar: todavia no hay de donde comparar.
    #[test]
    fn kicks_beat_at_any_volume() {
        const SECS: f64 = 15.0;
        let bass: Vec<f32> = (0..(SECS * RATE) as usize).map(|i| (std::f64::consts::TAU * 98.0 * i as f64 / RATE).sin() as f32).collect();
        let song: Vec<f32> = (0..(SECS * RATE) as usize).map(|i| song(i as f64 / RATE)).collect();
        let cases = [
            ("kicks -20", kicks(SECS, db(-20.0))),
            ("kicks -35", kicks(SECS, db(-35.0))),
            ("kicks -35 + pink -50", mix(kicks(SECS, db(-35.0)), &noise(SECS, db(-50.0), true))),
            ("kicks -35 + pink -45", mix(kicks(SECS, db(-35.0)), &noise(SECS, db(-45.0), true))),
            ("kicks -30 + pink -40", mix(kicks(SECS, db(-30.0)), &noise(SECS, db(-40.0), true))),
            ("song -15", at_rms(song.clone(), db(-15.0))),
            ("song -40", at_rms(song.clone(), db(-40.0))),
            ("song + steady bass -30", at_rms(song.iter().zip(&bass).map(|(s, b)| s + b * 0.4).collect(), db(-30.0))),
        ];
        for (name, sig) in &cases {
            for fps in [30.0, 60.0] {
                let (hit, all, extra) = on_the_kicks(&beats(sig, fps), SECS);
                eprintln!("{name} dBFS, {fps} fps: {hit}/{all} kicks, {extra} extra");
                assert!(hit + 1 >= all && extra == 0, "{name} {fps} fps: {hit}/{all}, {extra} extra");
            }
        }
    }

    /// Subir de golpe el volumen de algo parejo golpea una vez como mucho.
    #[test]
    fn a_volume_step_beats_once() {
        for (lo, hi) in [(-40.0, -20.0), (-60.0, -30.0)] {
            let sig: Vec<f32> = (0..10 * RATE as usize)
                .map(|i| {
                    let t = i as f64 / RATE;
                    (std::f64::consts::TAU * 80.0 * t).sin() as f32 * db(if t < 5.02 { lo } else { hi }) * std::f32::consts::SQRT_2
                })
                .collect();
            for fps in [30.0, 60.0] {
                let b = beats(&sig, fps);
                eprintln!("80 Hz {lo} -> {hi} dBFS, {fps} fps: {} beats", b.len());
                assert!(b.len() <= 1 && b.iter().all(|t| (5.02..5.2).contains(t)), "{lo} -> {hi} {fps} fps: {b:?}");
            }
        }
    }
}
