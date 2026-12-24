//! `etherm --check-design <nombre|carpeta> [--render modo] [--live diseño] [--output n] [--size 164x46] [--at 0,14.5,15.5]
//! [--out carpeta]`: prueba un diseño (design.rs) sin abrir ninguna ventana. Dice todos los problemas del JSON y de los shaders
//! (con su linea), cuanto tarda cada cuadro y, con `--out`, deja una foto de la terminal en cada
//! segundo de `--at`, dibujada con el renderer de verdad: el cover, un prompt y el overlay. `--live`
//! pone otro diseño como overlay vivo encima (`[live] overlay`), y `--output` escribe `n` lineas
//! despues del prompt, como un comando, para ver como queda con el cover ya ido para arriba.
//!
//! Es como se arma un diseño sin verlo en vivo (Claude), y conviene pasarlo antes de usar uno: un
//! shader que se cuelga se lleva puesto a este proceso y no a las pestañas.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, IStream, CLSCTX_INPROC_SERVER};

use super::design::{self, Design};
use super::fetch::{MediaPlan, Src};
use super::live::{self, Frame, Live, Source};
use super::style::Img;
use super::{fetch, info, media, overlay};
use crate::config::{Config, Style};
use crate::render::{Consts, GpuCell, Kind, Renderer};

/// Guarda una imagen (BGRA premultiplicado) como PNG.
pub fn save_png(path: &Path, img: &Img) -> Result<()> {
    media::com();
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let s = f.CreateStream()?;
        s.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        e.Initialize(&s.cast::<IStream>()?, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        e.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.SetSize(img.w, img.h)?;
        let bytes = std::slice::from_raw_parts(img.px.as_ptr() as *const u8, img.px.len() * 4);
        let bmp = f.CreateBitmapFromMemory(img.w, img.h, &GUID_WICPixelFormat32bppPBGRA, img.w * 4, bytes)?;
        frame.WriteSource(&bmp, std::ptr::null())?;
        frame.Commit()?;
        e.Commit()
    }
}

/// Una imagen del cover con el reloj a mano.
struct Reel {
    src: Box<dyn Source>,
    now: Option<Frame>,
    /// Hasta cuando dura el cuadro de ahora (ms).
    until: u64,
    frames: u32,
    cost: Duration,
}

impl Reel {
    fn seek(&mut self, ms: u64) {
        while self.now.is_none() || self.until <= ms {
            let t = Instant::now();
            let Some((f, d)) = self.src.next() else { break };
            self.cost += t.elapsed();
            self.frames += 1;
            self.until += d.max(1) as u64;
            self.now = Some(f);
        }
    }
}

/// Un cuadro quieto.
struct Still(Option<Frame>);

impl Source for Still {
    fn next(&mut self) -> Option<(Frame, u32)> {
        self.0.take().map(|f| (f, 1000))
    }
    fn rewind(&mut self) -> bool {
        false
    }
}

/// Hasta donde llega `--at`: dos dias, para ver un overlay con `Time` grande y su vuelta (overlay.rs).
const MAX_AT: f64 = 2.0 * 86_400.0;
/// Mas que esto entre un segundo pedido y el anterior no se anda cuadro por cuadro: el reloj salta a
/// `RUN_UP` segundos antes y anda desde ahi (lo que recuerda el overlay es el de ese ultimo tramo).
const JUMP: f64 = 3600.0;
const RUN_UP: f64 = 60.0;

struct Args {
    design: String,
    /// El modo de render (vacio: el de fabrica del diseño).
    render: String,
    /// El overlay vivo encima (vacio: ninguno).
    live: String,
    /// Lineas de salida despues del prompt.
    output: u16,
    /// Cuantos hay conectados, inventados (people.rs), y donde esta el mouse (en pixeles).
    people: usize,
    mouse: Option<(i32, i32)>,
    cols: u16,
    rows: u16,
    at: Vec<f64>,
    out: Option<PathBuf>,
}

fn parse(args: &[String]) -> std::result::Result<Args, String> {
    const USE: &str = "etherm --check-design <name or folder> [--render mode] [--live design] [--output lines] [--people 1..24] [--mouse x,y] [--size 164x46] [--at 0,14.5,15.5] [--out folder]";
    let mut a = Args { design: String::new(), render: String::new(), live: String::new(), output: 0, people: 1, mouse: None, cols: 164, rows: 46, at: vec![0.0], out: None };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{x} needs a value.\n{USE}"));
        match x.as_str() {
            "--size" => {
                let v = val()?;
                let (c, r) = v.split_once('x').and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?))).ok_or_else(|| format!("--size {v}: columns x rows, like 164x46"))?;
                (a.cols, a.rows) = (c, r);
            }
            "--at" => {
                let v = val()?;
                a.at = v.split(',').map(|s| s.trim().parse::<f64>().ok().filter(|n| (0.0..=MAX_AT).contains(n))).collect::<Option<_>>().ok_or_else(|| format!("--at {v}: seconds, like 0,14.5"))?;
                a.at.sort_by(f64::total_cmp);
            }
            "--out" => a.out = Some(PathBuf::from(val()?)),
            "--render" => a.render = val()?.trim().to_lowercase(),
            "--live" => a.live = val()?.trim().to_string(),
            "--people" => {
                let v = val()?;
                a.people = v.parse().ok().filter(|n| (1..=super::people::SLOTS).contains(n)).ok_or_else(|| format!("--people {v}: from 1 to {}", super::people::SLOTS))?;
            }
            "--mouse" => {
                let v = val()?;
                a.mouse = Some(v.split_once(',').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?))).ok_or_else(|| format!("--mouse {v}: pixels, like 400,300"))?);
            }
            "--output" => {
                let v = val()?;
                a.output = v.parse().ok().filter(|n| *n <= 1000).ok_or_else(|| format!("--output {v}: lines, from 0 to 1000"))?;
            }
            s if !s.starts_with("--") && a.design.is_empty() => a.design = s.to_string(),
            s => return Err(format!("Unknown option {s}.\n{USE}")),
        }
    }
    if a.design.is_empty() {
        return Err(format!("{USE}\nDesigns: {}", design::list().join(", ")));
    }
    if !(10..=400).contains(&a.cols) || !(4..=200).contains(&a.rows) {
        return Err("--size: from 10x4 to 400x200".into());
    }
    Ok(a)
}

/// `n` lineas de salida de un comando que se parece a `dir` (`--output`).
fn output(n: u16) -> Vec<u8> {
    let mut s = String::from("\r\n");
    for i in 0..n {
        let size = (i as u64 * 7919 + 311) % 90_000;
        s.push_str(&format!("-a---   18/12/2026  14:{:02}   {size:>8}  notes-{i:03}.md\r\n", i % 60));
    }
    s.into_bytes()
}

/// Lo que dice el chequeo y si esta bien.
pub fn run(args: &[String], cfg: &Config, look: &Style) -> (String, bool) {
    let a = match parse(args) {
        Ok(a) => a,
        Err(e) => return (format!("{e}\n"), false),
    };
    let mut log = String::new();
    let ok = check(&a, cfg, look, &mut log).unwrap_or_else(|e| {
        let _ = writeln!(log, "error   {e}");
        false
    });
    let _ = writeln!(log, "{}", if ok { "OK" } else { "Not OK: the cover or the overlay will not show." });
    (log, ok)
}

fn check(a: &Args, cfg: &Config, look: &Style, log: &mut String) -> std::result::Result<bool, String> {
    let dir = design::find(&a.design).ok_or_else(|| format!("no design {:?} (a name in {}, or a folder with a {})", a.design, design::home().unwrap_or_default().display(), design::FILE))?;
    let _ = writeln!(log, "design  {}", dir.display());
    let pal = &look.palette;
    let (d, mut issues) = Design::load_mode(&dir, pal, &a.render).map_err(|e| e.to_string())?;
    if !d.mode.is_empty() {
        let _ = writeln!(log, "render  {}", d.mode);
    }
    let shell = crate::pty::for_profile(cfg, &cfg.profiles.default).or_else(|_| crate::pty::resolve(&[]))?;
    let mut ctx = info::Ctx::read(&shell.program, &shell.name, &std::env::current_dir().unwrap_or_default());
    (ctx.font, ctx.font_pt) = (look.fonts.first().cloned().unwrap_or_default(), look.size_pt);

    // Todas las imagenes, en el orden en que se piden.
    let mut plans: Vec<MediaPlan> = Vec::new();
    let first = design::build(&d, &ctx, a.cols, a.rows, &mut |m, _, _| {
        plans.push(m.clone());
        None
    });
    issues.extend(first.issues.into_iter().filter(|i| i.text != "could not be read"));
    let (_, over) = design::overlays(&d);
    issues.extend(over);
    // Los otros modos propios tambien se leen: lo que tengan de mas, con su nombre (cada uno se ve
    // con su --render).
    if a.render.is_empty() {
        let mut seen: Vec<String> = issues.iter().map(|i| i.to_string()).collect();
        for (m, _) in design::modes_of(&dir).0.into_iter().filter(|(m, _)| *m != d.mode) {
            let Ok((x, mut more)) = Design::load_mode(&dir, pal, &m) else { continue };
            more.extend(design::build(&x, &ctx, a.cols, a.rows, &mut |_, _, _| None).issues.into_iter().filter(|i| i.text != "could not be read"));
            more.extend(design::overlays(&x).1);
            if let Err(e) = overlay::build(&x) {
                more.push(design::Issue { at: String::new(), text: e, error: true });
            }
            for mut i in more {
                if seen.contains(&i.to_string()) {
                    continue;
                }
                seen.push(i.to_string());
                i.text = format!("{} (render {m})", i.text);
                issues.push(i);
            }
        }
    }
    for i in &issues {
        let _ = writeln!(log, "{} {i}", if i.error { "error  " } else { "warning" });
    }
    let mut ok = !issues.iter().any(|i| i.error);
    for p in &plans {
        if let Src::Design(s) = &p.src {
            if s.code.is_some() {
                if let Err(e) = s.compile() {
                    ok = false;
                    let _ = writeln!(log, "error   {e}");
                }
            }
        }
    }
    let built = match overlay::build(&d) {
        Ok(b) => b,
        Err(e) => {
            if !issues.iter().any(|i| i.to_string() == e) {
                let _ = writeln!(log, "error   {e}");
            }
            return Ok(false);
        }
    };
    // El overlay vivo, encima (`[live] overlay`): en su modo de fabrica, como lo pone una pestaña.
    let live = match a.live.as_str() {
        "" => None,
        name => {
            let ldir = design::find(name).ok_or_else(|| format!("--live: no design {name:?}"))?;
            let _ = writeln!(log, "live    {}", ldir.display());
            let (ld, li) = Design::load_mode(&ldir, pal, "").map_err(|e| format!("live: {e}"))?;
            let (_, lo) = design::overlays(&ld);
            for i in li.iter().chain(&lo) {
                let _ = writeln!(log, "{} live: {i}", if i.error { "error  " } else { "warning" });
            }
            ok &= !li.iter().chain(&lo).any(|i| i.error);
            match overlay::build(&ld) {
                Ok(b) => Some(b),
                Err(e) => {
                    let _ = writeln!(log, "error   live: {e}");
                    return Ok(false);
                }
            }
        }
    };
    if !ok {
        return Ok(false);
    }
    if d.cover().is_some() && (a.cols < first.min.0 || a.rows < first.min.1) {
        let _ = writeln!(log, "warning the cover needs a window of {}x{}: nothing at {}x{}", first.min.0, first.min.1, a.cols, a.rows);
    }

    // El renderer de verdad, sobre una textura.
    let gpu = |e: windows::core::Error| format!("Direct3D: {}", e.message());
    crate::view::set_look(cfg);
    let mut r = Renderer::prepare(look, 96, Kind::Gpu).and_then(|p| p.offscreen()).map_err(gpu)?;
    let m = r.metrics();
    let pad = 8u32;
    let (w, h) = (a.cols as u32 * m.cell_w + pad * 2, a.rows as u32 * m.cell_h + pad * 2);
    r.canvas(w, h).map_err(gpu)?;
    r.over.clock = Some(0.0);
    r.over.crowd = a.people;
    r.over.install(&r.device.clone(), overlay::Which::Cover, &built, pal).map_err(gpu)?;
    // Su overlay es el del diseño: dibuja el arte sobre las marcas.
    r.over.art = true;
    if let Some(l) = &live {
        r.over.install(&r.device.clone(), overlay::Which::Live, l, pal).map_err(gpu)?;
    }

    let mut reels: Vec<Reel> = plans.iter().map(|p| Reel { src: fetch::frames(p), now: None, until: 0, frames: 0, cost: Duration::ZERO }).collect();
    let mut over_cost = (Duration::ZERO, 0u32);
    let mut clock = 0.0f64;
    let mut cells: Vec<GpuCell> = Vec::new();
    for &t in &a.at {
        let mut n = 0;
        for x in &mut reels {
            x.seek((t * 1000.0) as u64);
        }
        let mut stills: Vec<Arc<Live>> = Vec::new();
        let b = design::build(&d, &ctx, a.cols, a.rows, &mut |_, c, rw| {
            let f = reels.get(n)?.now.as_ref().map(|f| Frame { w: f.w, h: f.h, px: f.px.clone() });
            n += 1;
            let l = live::create(c, rw, 1.0, Box::new(Still(f)))?;
            if !l.ready(Duration::from_secs(5)) {
                return None;
            }
            stills.push(l.clone());
            Some(l)
        });
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = Arc::new(crate::emu::Shared::new(pal.clone()));
        let mut emu = crate::emu::Emu::new(a.cols as usize, a.rows as usize, crate::emu::Listener { tx, shared });
        emu.feed(&b.bytes.unwrap_or_default());
        emu.feed(&crate::settings::sample::prompt_only(None, None));
        if a.output > 0 {
            emu.feed(&output(a.output));
            emu.feed(&crate::settings::sample::prompt_only(None, None));
        }
        let mut v = crate::view::ViewState { focused: true, cursor_on: true, link: None, search: None, highlighter: None, hud: None, message: None, notice: None, hints: None };
        for _ in 0..2 {
            crate::view::build(&mut emu, &mut r, &mut v, pal, &mut cells);
            if !r.atlas_full {
                break;
            }
            r.clear_glyphs();
        }
        let consts = Consts {
            cell: [m.cell_w, m.cell_h],
            origin: [pad, pad],
            grid: [a.cols as u32, a.rows as u32],
            zoom: 1.0,
            atlas_cols: r.atlas_cols(),
            bg: pal.bg,
            img_cell: [crate::emu::IMAGE_CELL.0, crate::emu::IMAGE_CELL.1],
            underline: [m.underline_pos, m.underline_thick],
            cursor: pal.cursor,
            scroll_color: pal.dim,
            ..Default::default()
        };
        r.place_over(&consts, 1.0, emu.cover_shift);
        r.place_cover(&consts, emu.cover_place(), true);
        if let Some((x, y)) = a.mouse {
            r.over.mouse(x, y, None);
        }
        // El overlay, cuadro por cuadro hasta ese segundo (lo que recuerda depende de eso).
        if t - clock > JUMP {
            clock = t - RUN_UP;
        }
        while r.over.active() && clock + 1.0 / 30.0 < t {
            clock += 1.0 / 30.0;
            r.over.clock = Some(clock);
            let s = Instant::now();
            if !r.over.ready(w, h) {
                r.draw(&cells, &consts, &[]).map_err(gpu)?;
            } else {
                r.draw_over(&[]).map_err(gpu)?;
            }
            // Cada cuadro hasta que la placa lo termina: lo que se mide es lo que cuesta de verdad.
            r.finish();
            over_cost = (over_cost.0 + s.elapsed(), over_cost.1 + 1);
        }
        clock = t;
        r.over.clock = Some(clock);
        r.draw(&cells, &consts, &[]).map_err(gpu)?;
        if let Some(out) = &a.out {
            std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
            let mode = if a.render.is_empty() { String::new() } else { format!("-{}", d.mode) };
            // El nombre de la carpeta del vivo (se pudo pedir con su ruta).
            let live = design::find(&a.live).and_then(|d| d.file_name().map(|n| format!("+{}", n.to_string_lossy()))).unwrap_or_default();
            let lines = if a.output == 0 { String::new() } else { format!("-output{}", a.output) };
            let folk = if a.people > 1 { format!("-people{}", a.people) } else { String::new() };
            let path = out.join(format!("{}{mode}{live}{folk}{lines}-{t:.2}s.png", dir.file_name().unwrap_or_default().to_string_lossy()));
            let img = r.read_back().map_err(gpu)?;
            save_png(&path, &img).map_err(|e| format!("{}: {}", path.display(), e.message()))?;
            let _ = writeln!(log, "picture {}", path.display());
        }
        for l in stills {
            live::retire(l.id);
        }
    }
    if let Some(p) = super::anim::problem() {
        let _ = writeln!(log, "error   {p}");
        ok = false;
    }
    for (i, x) in reels.iter().enumerate() {
        if x.frames > 1 {
            let _ = writeln!(log, "image {i}: {} frames, {:.2} ms each", x.frames, x.cost.as_secs_f64() * 1000.0 / x.frames as f64);
        }
    }
    if over_cost.1 > 0 {
        let _ = writeln!(log, "overlay: {} frames, {:.2} ms each", over_cost.1, over_cost.0.as_secs_f64() * 1000.0 / over_cost.1 as f64);
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_pretend_people() {
        let p = |s: &str| parse(&s.split(' ').map(str::to_string).collect::<Vec<_>>());
        let a = p("x --people 10 --mouse 400,-3").unwrap();
        assert_eq!((a.people, a.mouse), (10, Some((400, -3))));
        assert!(p("x --people 0").is_err() && p("x --people 25").is_err() && p("x --mouse 4").is_err());
    }

    #[test]
    fn reads_its_options() {
        let p = |s: &str| parse(&s.split(' ').map(str::to_string).collect::<Vec<_>>());
        let a = p("cat --size 120x30 --at 3,1.5 --out x --render ASCII").unwrap();
        assert_eq!((a.design.as_str(), a.cols, a.rows, a.at, a.render.as_str()), ("cat", 120, 30, vec![1.5, 3.0], "ascii"));
        // Hasta dos dias (Time grande y su vuelta); mas, no.
        assert_eq!(p("cat --at 86400.5").unwrap().at, vec![86400.5]);
        let a = p("gargantua --live gloamwater --output 60").unwrap();
        assert_eq!((a.live.as_str(), a.output), ("gloamwater", 60));
        assert!(p("cat --output many").is_err() && p("cat --output 5000").is_err() && p("cat --live").is_err());
        assert!(p("cat --at 200000").is_err());
        assert!(p("cat --size 120").is_err() && p("--out").is_err() && p("cat --nope").is_err() && p("cat --size 2x2").is_err());
    }
}
