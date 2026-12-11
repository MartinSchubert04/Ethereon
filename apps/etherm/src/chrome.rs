//! La barra de titulo y el panel de la terminal, como los de Ethereon (Titlebar.svelte y
//! TermPane.svelte, con las medidas del tema neovim de la captura de referencia): boton de menu,
//! pestañas (icono, nombre, cerrar; la activa con caja y borde), "+ New tab", minimizar /
//! maximizar / cerrar, y debajo la terminal dentro de un panel con borde de 1 px y esquinas
//! redondeadas.
//!
//! Todo se mide en pixeles CSS de Ethereon y se pasa a pixeles de la pantalla con la escala del
//! monitor (ppp / 96), redondeando cada borde como el navegador. Los colores salen de la paleta
//! (fondo y letra), con las mismas proporciones que el tema neovim tiene respecto de su fondo y
//! su letra: con la paleta de la captura dan exactamente esos grises.
//!
//! Cada cuadro se arma de nuevo (son unas decenas de rectangulos) y se guardan las zonas para
//! saber que hay bajo el mouse.

use crate::config::{Config, Palette};
use crate::render::Renderer;
use crate::ui::{Icon, Quad, Sprite};

/// Alto de la barra (con su borde de abajo), en pixeles CSS.
const BAR: f32 = 46.0;
/// Margen del panel de la terminal (`.pane { padding: 12px }`).
const PANE_PAD: f32 = 12.0;
/// Relleno adentro del panel (`.term { padding: 10px 4px 4px 12px }`).
const TERM_PAD: [f32; 4] = [10.0, 4.0, 4.0, 12.0];
/// Radios del tema neovim (`--radius`, `--radius-sm`).
const RADIUS: f32 = 6.0;
const RADIUS_SM: f32 = 4.0;
/// Botones de la ventana.
const WIN_BTN: f32 = 46.0;
const TAB_H: f32 = 32.0;
const TAB_MAX: f32 = 240.0;
const TAB_FONT: f32 = 13.0;
const GAP: f32 = 6.0;

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 255) as f32;
        let y = ((b >> s) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

const OPAQUE: u32 = 0xFF00_0000;

fn alpha(c: u32, a: f32) -> u32 {
    (((a * 255.0).round() as u32) << 24) | (c & 0xFF_FFFF)
}

/// Colores de la interfaz (los nombres son las variables CSS de Ethereon).
pub struct Colors {
    pub bar: u32,
    pub panel: u32,
    pub panel2: u32,
    pub line: u32,
    pub line_strong: u32,
    pub text: u32,
    pub text2: u32,
    pub text3: u32,
    pub accent: u32,
    /// ARGB: blanco (o negro en paletas claras) al 5 %.
    pub hover: u32,
}

impl Colors {
    pub fn new(p: &Palette) -> Self {
        let (bg, fg) = (p.bg, p.fg);
        Self {
            // color-mix(in srgb, var(--bg) 82%, #000)
            bar: mix(bg, 0, 0.18),
            panel: mix(bg, fg, 0.035),
            panel2: mix(bg, fg, 0.075),
            line: mix(bg, fg, 0.13),
            line_strong: mix(bg, fg, 0.23),
            text: fg,
            text2: mix(bg, fg, 0.71),
            text3: mix(bg, fg, 0.43),
            accent: mix(bg, fg, 0.98),
            hover: if p.light { 0x0D00_0000 } else { 0x0DFF_FFFF },
        }
    }
}

/// Lo que se puede tocar en la barra.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Menu,
    Tab(usize),
    TabClose(usize),
    NewTab,
    Min,
    Max,
    Close,
}

pub struct Tab<'a> {
    pub label: &'a str,
    /// La shell sigue viva (si no, el icono va apagado).
    pub alive: bool,
}

/// Escala del monitor y medidas en pixeles de la pantalla.
#[derive(Clone, Copy)]
pub struct Geom {
    pub s: f32,
    pub w: u32,
    pub h: u32,
}

impl Geom {
    fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    /// Grosor de los bordes de 1 px CSS: el navegador los deja en pixeles enteros.
    fn hair(&self) -> f32 {
        self.s.floor().max(1.0)
    }

    pub fn bar_height(&self) -> u32 {
        self.px(BAR) as u32
    }

    /// El panel de la terminal (con su borde), x0 y0 x1 y1.
    pub fn panel(&self) -> [f32; 4] {
        let m = self.px(PANE_PAD);
        let top = self.px(BAR + PANE_PAD);
        [m, top, (self.w as f32 - m).max(m + 1.0), (self.h as f32 - m).max(top + 1.0)]
    }

    /// Donde van las celdas: origen y el lugar disponible (x0 y0 x1 y1).
    pub fn grid(&self) -> [u32; 4] {
        let p = self.panel();
        let b = self.hair();
        let x0 = p[0] + b + self.px(TERM_PAD[3]);
        let y0 = p[1] + b + self.px(TERM_PAD[0]);
        let x1 = (p[2] - b - self.px(TERM_PAD[1])).max(x0);
        let y1 = (p[3] - b - self.px(TERM_PAD[2])).max(y0);
        [x0 as u32, y0 as u32, x1 as u32, y1 as u32]
    }

    /// Ancho y alto de la ventana para una grilla de `cols` x `rows` celdas.
    pub fn window_for(&self, cols: u32, rows: u32, cell_w: u32, cell_h: u32) -> (u32, u32) {
        let b = 2.0 * self.hair();
        let w = 2.0 * self.px(PANE_PAD) + b + self.px(TERM_PAD[1]) + self.px(TERM_PAD[3]) + (cols * cell_w) as f32;
        let h = self.px(BAR + PANE_PAD) + self.px(PANE_PAD) + b + self.px(TERM_PAD[0]) + self.px(TERM_PAD[2]) + (rows * cell_h) as f32;
        (w as u32, h as u32)
    }
}

#[derive(Default)]
pub struct Chrome {
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    hits: Vec<(Hit, [f32; 4])>,
    /// Donde termina la ultima pestaña ("+ New tab" incluido): lo de la derecha es para arrastrar.
    pub tabs_end: f32,
    /// La pestaña que se esta arrastrando para cambiarla de lugar (ver tabdrag.rs).
    pub drag: Option<usize>,
}

struct Out<'a> {
    g: Geom,
    q: &'a mut Vec<Quad>,
}

impl Out<'_> {
    /// Rectangulo en pixeles CSS (se redondea cada borde).
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: u32, radius: f32) -> [f32; 4] {
        let g = self.g;
        let r = [g.px(x), g.px(y), g.px(x + w), g.px(y + h)];
        if fill >> 24 != 0 {
            self.q.push(Quad { rect: r, fill, radius: radius * g.s, ..Default::default() });
        }
        r
    }

    fn framed(&mut self, r: [f32; 4], fill: u32, border: u32, radius: f32) {
        let bw = self.g.hair();
        self.q.push(Quad { rect: r, fill, border, border_w: bw, radius: radius * self.g.s, ..Default::default() });
    }

    /// Pedazo del atlas con la esquina en (x, y) pixeles de pantalla.
    fn sprite(&mut self, s: Sprite, x: f32, y: f32, tint: u32) {
        let x = x.round() - s.lead as f32;
        let y = y.round();
        self.q.push(Quad { rect: [x, y, x + s.w as f32, y + s.h as f32], uv: [s.x as f32, s.y as f32], tint, ..Default::default() });
    }

    /// Icono de `size` px CSS centrado en (cx, cy) CSS.
    fn icon(&mut self, r: &mut Renderer, icon: Icon, size: f32, cx: f32, cy: f32, color: u32) {
        let s = self.g.s;
        if let Some(sp) = r.ui_icon(icon, size * s) {
            self.sprite(sp, (cx - size / 2.0) * s, (cy - size / 2.0) * s, color);
        }
    }
}

impl Chrome {
    /// Que hay en (x, y) de la ventana, si es algo de la barra.
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        self.hits.iter().rev().find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]).map(|(h, _)| *h)
    }

    /// Donde esta la pestaña `i` (x0 y0 x1 y1), segun el ultimo cuadro.
    pub fn tab_rect(&self, i: usize) -> Option<[f32; 4]> {
        self.hits.iter().find(|(h, _)| *h == Hit::Tab(i)).map(|(_, r)| *r)
    }

    /// Arma la barra y el panel en `out`. `cfg`: las opciones de la barra y las pestañas (`[tabs]`,
    /// `[titlebar]`, `[window]`; las agrega el paquete B).
    #[allow(clippy::too_many_arguments)]
    pub fn build(&mut self, r: &mut Renderer, c: &Colors, g: Geom, tabs: &[Tab], active: usize, maximized: bool, _cfg: &Config, out: &mut Vec<Quad>) {
        for attempt in 0..2 {
            out.clear();
            self.hits.clear();
            self.draw(r, c, g, tabs, active, maximized, out);
            if !r.ui_full() || attempt == 1 {
                break;
            }
            // El atlas de la interfaz se lleno (muchos nombres distintos): de nuevo desde cero.
            r.ui_clear();
        }
    }

    fn draw(&mut self, r: &mut Renderer, c: &Colors, g: Geom, tabs: &[Tab], active: usize, maximized: bool, q: &mut Vec<Quad>) {
        let s = g.s;
        let width = g.w as f32 / s;
        let mut o = Out { g, q };
        let hover = self.hover;
        let content = BAR - 1.0; // la barra sin su borde de abajo
        let mid = content / 2.0;

        // Barra y su borde.
        let bar_h = g.px(BAR);
        o.q.push(Quad { rect: [0.0, 0.0, g.w as f32, bar_h], fill: OPAQUE | c.bar, ..Default::default() });
        o.q.push(Quad { rect: [0.0, bar_h - g.hair(), g.w as f32, bar_h], fill: OPAQUE | c.line, ..Default::default() });

        // Panel de la terminal: solo el borde (adentro ya esta el fondo de la grilla).
        let p = g.panel();
        o.framed(p, 0, OPAQUE | c.line, RADIUS);

        // Menu.
        let on = hover == Some(Hit::Menu);
        let rr = o.rect(6.0, mid - 17.0, 34.0, 34.0, if on { c.hover } else { 0 }, RADIUS_SM);
        self.hits.push((Hit::Menu, rr));
        o.icon(r, Icon::Menu, 17.0, 23.0, mid, OPAQUE | if on { c.text } else { c.text2 });

        // Botones de la ventana.
        let controls = width - 3.0 * WIN_BTN;
        let buttons = [(Hit::Min, Icon::Minus, 15.0), (Hit::Max, if maximized { Icon::Copy } else { Icon::Square }, 12.0), (Hit::Close, Icon::X, 16.0)];
        for (i, (h, icon, size)) in buttons.into_iter().enumerate() {
            let x = controls + i as f32 * WIN_BTN;
            let on = hover == Some(h);
            let fill = match (on, h) {
                (true, Hit::Close) => OPAQUE | 0xC42B1C,
                (true, _) => c.hover,
                _ => 0,
            };
            let rr = o.rect(x, 0.0, WIN_BTN, content, fill, 0.0);
            self.hits.push((h, rr));
            let color = match (on, h) {
                (true, Hit::Close) => OPAQUE | 0xFFFFFF,
                (true, _) => OPAQUE | c.text,
                _ => OPAQUE | c.text2,
            };
            o.icon(r, icon, size, x + WIN_BTN / 2.0, mid, color);
        }

        // Pestañas: medidas de cada una con su nombre entero.
        let fixed = 1.0 + 12.0 + 14.0 + 8.0 + 8.0 + 18.0 + 10.0 + 1.0;
        let labels: Vec<Option<Sprite>> = tabs.iter().map(|t| r.ui_text(t.label, TAB_FONT * s)).collect();
        let natural: Vec<f32> = labels.iter().map(|l| (fixed + l.map(|l| l.adv / s).unwrap_or(0.0)).min(TAB_MAX)).collect();
        let new_label = r.ui_text("New tab", TAB_FONT * s);
        let new_w = 1.0 + 10.0 + 15.0 + 8.0 + new_label.map(|l| l.adv / s).unwrap_or(0.0) + 10.0 + 1.0;
        let start = 6.0 + 34.0 + GAP;
        // Si no entran, todas del mismo ancho (como .crowded en Ethereon), y queda un margen
        // para arrastrar la ventana.
        let room = controls - start - new_w - GAP - 24.0;
        let n = tabs.len() as f32;
        let total: f32 = natural.iter().sum::<f32>() + GAP * (n - 1.0).max(0.0);
        let even = if total > room && n > 0.0 { Some(((room - GAP * (n - 1.0)) / n).max(36.0)) } else { None };

        let mut x = start;
        let y = mid - TAB_H / 2.0;
        for (i, t) in tabs.iter().enumerate() {
            let w = even.unwrap_or(natural[i]);
            let is_on = i == active;
            let hovered = matches!(hover, Some(Hit::Tab(k)) | Some(Hit::TabClose(k)) if k == i);
            let fill = if is_on || hovered { c.panel2 } else { c.panel };
            let rr = [g.px(x), g.px(y), g.px(x + w), g.px(y + TAB_H)];
            o.framed(rr, OPAQUE | fill, if is_on { OPAQUE | c.line_strong } else { 0 }, RADIUS_SM);
            self.hits.push((Hit::Tab(i), rr));
            let color = if is_on || hovered { c.text } else { c.text2 };
            // Muy angosta: solo el icono, centrado (como .tiny).
            // Angosta (.slim): menos relleno y la X solo en la activa o bajo el mouse, encima del
            // borde derecho, asi el nombre se queda con el lugar. Muy angosta (.tiny): solo el
            // icono, centrado (se cierra con el boton del medio o Ctrl Shift W).
            let tiny = w < 56.0;
            let slim = !tiny && even.is_some() && w < 120.0;
            let (pad_l, gap) = if slim { (8.0, 6.0) } else { (12.0, 8.0) };
            let icon_x = if tiny { x + w / 2.0 } else { x + 1.0 + pad_l + 7.0 };
            o.icon(r, Icon::Terminal, 14.0, icon_x, mid, OPAQUE | if t.alive { c.accent } else { c.text3 });
            if !tiny {
                let label_x = x + 1.0 + pad_l + 14.0 + gap;
                let room = if slim { w - (1.0 + 8.0 + 14.0 + 6.0 + 8.0 + 1.0) } else { w - fixed };
                if let Some(l) = labels[i] {
                    let l = if l.adv / s <= room + 0.5 { Some(l) } else { fit(r, t.label, room * s, l, TAB_FONT * s) };
                    if let Some(l) = l {
                        o.sprite(l, label_x * s, mid * s - l.h as f32 / 2.0, OPAQUE | color);
                    }
                }
                let on_x = hover == Some(Hit::TabClose(i));
                if !slim || is_on || hovered {
                    let xx = if slim { x + w - 4.0 - 18.0 } else { x + w - 1.0 - 10.0 - 18.0 };
                    if slim {
                        // Tapa el final del nombre, como `background: inherit` en Ethereon.
                        o.rect(xx - 4.0, mid - 9.0, 22.0, 18.0, OPAQUE | fill, 4.0);
                    }
                    let xr = o.rect(xx, mid - 9.0, 18.0, 18.0, if on_x { c.hover } else { 0 }, 4.0);
                    self.hits.push((Hit::TabClose(i), xr));
                    let a = match (on_x, slim) {
                        (true, _) => 1.0,
                        (false, true) => 0.85,
                        _ => 0.55,
                    };
                    o.icon(r, Icon::X, 12.0, xx + 9.0, mid, alpha(color, a));
                }
            }
            x += w + GAP;
        }

        // "+ New tab".
        let on = hover == Some(Hit::NewTab);
        let rr = o.rect(x, y, new_w, TAB_H, if on { c.hover } else { 0 }, RADIUS_SM);
        self.hits.push((Hit::NewTab, rr));
        let color = OPAQUE | if on { c.text } else { c.text3 };
        o.icon(r, Icon::Plus, 15.0, x + 1.0 + 10.0 + 7.5, mid, color);
        if let Some(l) = new_label {
            o.sprite(l, (x + 1.0 + 10.0 + 15.0 + 8.0) * s, mid * s - l.h as f32 / 2.0, color);
        }
        self.tabs_end = g.px(x + new_w);
    }
}

/// El nombre recortado con "…" para que entre en `room` pixeles (la fuente es monoespaciada).
fn fit(r: &mut Renderer, label: &str, room: f32, full: Sprite, px: f32) -> Option<Sprite> {
    let n = label.chars().count().max(1);
    let adv = full.adv / n as f32;
    let keep = ((room / adv).floor() as usize).saturating_sub(1);
    if keep == 0 {
        return None;
    }
    let short: String = label.chars().take(keep).collect::<String>().trim_end().to_string() + "…";
    r.ui_text(&short, px)
}
