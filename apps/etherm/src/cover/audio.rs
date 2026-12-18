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
    /// 1 en el golpe y baja a 0, segundos desde el ultimo, cuantos hubo, 1 si suena algo.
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
    rises: std::collections::VecDeque<f32>,
    beat_at: f64,
    beats: u32,
    heard_at: f64,
}

impl Default for Ear {
    fn default() -> Self {
        Self { out: Heard::default(), buf: Vec::with_capacity(N), last: 0.0, top_db: -90.0, top_rms: 0.0, low: Vec::new(), rises: Default::default(), beat_at: -99.0, beats: 0, heard_at: -99.0 }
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
        let on = rms > SILENCE;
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

        let mag = if on { spectrum(s) } else { vec![0.0; N / 2] };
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
            ease(v, ((d - self.top_db) / RANGE + 1.0).clamp(0.0, 1.0));
        }
        let mean = |lo: f32, hi: f32| {
            let i = |f: f32| ((f / LOW).ln() / (HIGH / LOW).ln() * BANDS as f32).round() as usize;
            let b = &self.out.bands[i(lo)..i(hi)];
            b.iter().sum::<f32>() / b.len() as f32
        };
        let parts = [mean(LOW, 160.0), mean(160.0, 2000.0), mean(2000.0, HIGH)];
        ease(&mut self.out.levels[0], if on { rms / self.top_rms } else { 0.0 });
        self.out.levels[1..].copy_from_slice(&parts);

        // Un golpe: los graves crecen mucho mas de lo que venian creciendo.
        let low: Vec<f32> = mag[1..((170.0 / hz) as usize).clamp(2, N / 2)].to_vec();
        let rise: f32 = low.iter().zip(self.low.iter().chain(std::iter::repeat(&0.0))).map(|(a, b)| (a - b).max(0.0)).sum();
        self.low = low;
        let n = self.rises.len().max(1) as f32;
        let avg = self.rises.iter().sum::<f32>() / n;
        let dev = (self.rises.iter().map(|r| (r - avg).powi(2)).sum::<f32>() / n).sqrt();
        let most = self.rises.iter().copied().fold(0.0, f32::max);
        if on && rise > avg + 1.4 * dev && rise > most * 0.35 && rise > rms * 0.1 && now - self.beat_at > 0.26 {
            self.beat_at = now;
            self.beats = self.beats.wrapping_add(1);
        }
        self.rises.push_back(rise);
        if self.rises.len() > 60 {
            self.rises.pop_front();
        }
        let since = (now - self.beat_at).clamp(0.0, 99.0) as f32;
        self.out.beat = [if since < 98.0 { (-since / 0.14).exp() } else { 0.0 }, since, self.beats as f32, (now - self.heard_at < 0.6) as u32 as f32];

        // La onda arranca siempre en una subida por el cero, asi no tiembla.
        const STEP: usize = 4;
        let room = s.len().saturating_sub(WAVE * STEP);
        let from = (1..room).rev().find(|&i| s[i - 1] <= 0.0 && s[i] > 0.0).unwrap_or(room);
        let top = s.iter().fold(self.top_rms * 2.0, |m, v| m.max(v.abs()));
        for (i, w) in self.out.wave.iter_mut().enumerate() {
            *w = s.get(from + i * STEP).copied().unwrap_or(0.0) / top;
        }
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
}
