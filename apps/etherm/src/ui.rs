//! La interfaz encima de la grilla: barra de titulo, pestañas y el panel de la terminal (chrome.rs
//! arma los rectangulos), y lo que dibujen encima las pantallas de Etherm (settings, paleta de
//! comandos).
//!
//! Un segundo paso despues de la grilla: rectangulos con relleno, borde y esquinas redondeadas
//! (una funcion de distancia en el shader, asi el borde de 1 px y las esquinas salen suaves sin
//! geometria) y pedazos de un atlas propio con los textos y los iconos de la barra, teñidos del
//! color que toque. Son unas decenas de rectangulos: no cambia lo que cuesta un cuadro.
//!
//! Lo dibuja el mismo `Renderer` (render.rs) con su dispositivo: aca estan el atlas de la interfaz
//! (`Ui`), los iconos y el paso de dibujo (`impl Renderer`).

use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::render::{buffer, bytecode, Renderer};

const UI_VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ui_vs.cso"));
const UI_PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ui_ps.cso"));


/// Un rectangulo de la interfaz, en pixeles de la ventana.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Quad {
    /// x0, y0, x1, y1.
    pub rect: [f32; 4],
    /// ARGB (alfa 0 = sin relleno).
    pub fill: u32,
    /// ARGB del borde, de `border_w` pixeles hacia adentro.
    pub border: u32,
    pub radius: f32,
    pub border_w: f32,
    /// Origen en el atlas de la interfaz del pedazo a pintar (texto o icono), si `tint` tiene alfa.
    pub uv: [f32; 2],
    /// ARGB con que se tiñe el pedazo del atlas.
    pub tint: u32,
    /// Con alfa: el relleno va de `fill` (izquierda) a este color (derecha), como los deslizadores
    /// de color de settings.
    pub fill2: u32,
    /// Recorte vertical (y0, y1) en pixeles de la ventana; (0, 0) = sin recorte. Lo que se desplaza
    /// adentro de settings no se dibuja encima del buscador ni del pie.
    pub clip: [f32; 2],
}

/// Iconos de la barra: los de lucide que usa Ethereon, con sus mismos trazos (caja de 24, linea
/// de 2, puntas y uniones redondeadas).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Menu,
    X,
    Plus,
    Minus,
    Square,
    Copy,
    Terminal,
    Search,
    ChevronDown,
    ChevronRight,
    Check,
    /// Volver al valor por defecto (lucide rotate-ccw).
    Reset,
    Undo,
    Redo,
    Folder,
    File,
    Keyboard,
    Settings,
    /// Paquete B: un icono de Symbols Nerd Font Mono (el logo de la shell en la pestaña), centrado
    /// en la caja.
    Glyph(char),
}

/// Con que fuente va un texto de la interfaz.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub enum Face {
    /// JetBrains Mono negrita (la barra, los titulos).
    #[default]
    Bold,
    /// JetBrains Mono normal (el texto de settings).
    Regular,
    /// Una familia instalada, normal (el selector de fuentes muestra cada una en la suya).
    Family(String),
}

/// Un texto o icono ya ubicado en el atlas de la interfaz. `lead`: pixeles vacios a la izquierda
/// (lo que sobresale de la letra no se corta).
#[derive(Clone, Copy, Debug, Default)]
pub struct Sprite {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub lead: u32,
    /// Ancho exacto del texto (o lado del icono), en pixeles.
    pub adv: f32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum UiKey {
    /// Texto, tamaño en centesimos de pixel.
    Text(String, u32, Face),
    Icon(Icon, u32),
}

enum UiDraw {
    Text(IDWriteTextLayout),
    Icon(Icon, f32),
}

const UI_SHADER: &str = include_str!("shaders/ui.hlsl");

/// La fuente de la barra de Ethereon (tema neovim): JetBrains Mono en negrita (la pestaña pide
/// peso 560 y el navegador, que solo tiene 400 y 700, usa 700). Va adentro del exe (`Embedded`).
const UI_FAMILY: &str = "JetBrains Mono";

pub(crate) struct Ui {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    blend: ID3D11BlendState,
    consts: ID3D11Buffer,
    quads: Option<(ID3D11Buffer, ID3D11ShaderResourceView, usize)>,
    _tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    target: ID2D1Bitmap1,
    size: u32,
    /// Lado del atlas cuando no hay nada abierto (`grow` lo agranda mientras settings lo necesita).
    base: u32,
    /// Estante actual: x, y, alto.
    shelf: (u32, u32, u32),
    map: HashMap<UiKey, Sprite>,
    pending: Vec<(Sprite, UiDraw)>,
    full: bool,
    collection: Option<IDWriteFontCollection>,
    formats: HashMap<(u32, Face), IDWriteTextFormat>,
    factory: ID2D1Factory,
    stroke: ID2D1StrokeStyle,
}

impl Ui {
    /// `collection`: las fuentes del exe (sin ellas, la barra usa una monoespaciada del sistema).
    pub(crate) unsafe fn new(device: &ID3D11Device, d2d: &ID2D1DeviceContext, collection: Option<IDWriteFontCollection>) -> Result<Self> {
        let vsb = bytecode(UI_VS, UI_SHADER, "qvs", "vs_4_0")?;
        let psb = bytecode(UI_PS, UI_SHADER, "qps", "ps_4_0")?;
        let mut vs = None;
        let mut ps = None;
        device.CreateVertexShader(&vsb, None, Some(&mut vs))?;
        device.CreatePixelShader(&psb, None, Some(&mut ps))?;
        let mut bd = D3D11_BLEND_DESC::default();
        bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blend = None;
        device.CreateBlendState(&bd, Some(&mut blend))?;
        let consts = buffer(device, 16, D3D11_BIND_CONSTANT_BUFFER, 0, 0)?;

        let size = 1024u32;
        let (tex, srv, target) = atlas(device, d2d, size)?;
        let factory = d2d.GetFactory()?;
        let sp = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let stroke = factory.CreateStrokeStyle(&sp, None)?;
        Ok(Self {
            vs: vs.unwrap(),
            ps: ps.unwrap(),
            blend: blend.unwrap(),
            consts,
            quads: None,
            _tex: tex,
            srv,
            target,
            size,
            base: size,
            shelf: (0, 0, 0),
            map: HashMap::new(),
            pending: Vec::new(),
            full: false,
            collection,
            formats: HashMap::new(),
            factory,
            stroke,
        })
    }

    /// Otra interfaz en el mismo dispositivo (un panel de embed.rs): los mismos shaders, otro atlas.
    pub(crate) unsafe fn sibling(&self, device: &ID3D11Device, d2d: &ID2D1DeviceContext) -> Result<Self> {
        let consts = buffer(device, 16, D3D11_BIND_CONSTANT_BUFFER, 0, 0)?;
        let (tex, srv, target) = atlas(device, d2d, self.base)?;
        Ok(Self {
            vs: self.vs.clone(),
            ps: self.ps.clone(),
            blend: self.blend.clone(),
            consts,
            quads: None,
            _tex: tex,
            srv,
            target,
            size: self.base,
            base: self.base,
            shelf: (0, 0, 0),
            map: HashMap::new(),
            pending: Vec::new(),
            full: false,
            collection: self.collection.clone(),
            formats: HashMap::new(),
            factory: self.factory.clone(),
            stroke: self.stroke.clone(),
        })
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (mut x, mut y, mut sh) = self.shelf;
        if x + w > self.size {
            x = 0;
            y += sh;
            sh = 0;
        }
        if w > self.size || y + h > self.size {
            self.full = true;
            return None;
        }
        self.shelf = (x + w, y, sh.max(h));
        Some((x, y))
    }
}

/// La textura del atlas de la interfaz, de `size` de lado, y Direct2D dibujando en ella.
unsafe fn atlas(device: &ID3D11Device, d2d: &ID2D1DeviceContext, size: u32) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView, ID2D1Bitmap1)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size,
        Height: size,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    device.CreateTexture2D(&desc, None, Some(&mut tex))?;
    let tex: ID3D11Texture2D = tex.unwrap();
    let mut srv = None;
    device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
    let surface: IDXGISurface = tex.cast()?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: ManuallyDrop::new(None),
    };
    let target = d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
    Ok((tex, srv.unwrap(), target))
}

impl Renderer {
    fn ui_format(&mut self, px: f32, face: &Face) -> Result<IDWriteTextFormat> {
        let key = ((px * 100.0).round() as u32, face.clone());
        if let Some(f) = self.ui.formats.get(&key) {
            return Ok(f.clone());
        }
        let f = unsafe {
            let (family, coll): (&str, Option<IDWriteFontCollection>) = match (&self.ui.collection, face) {
                // Las que vienen dentro de Etherm estan en su coleccion, no en la del sistema.
                (Some(c), Face::Family(name)) if crate::settings::fontpick::EMBEDDED.contains(&name.as_str()) => (name.as_str(), Some(c.clone())),
                (_, Face::Family(name)) => (name.as_str(), None),
                (Some(c), _) => (UI_FAMILY, Some(c.clone())),
                (None, _) => ("Cascadia Mono", None),
            };
            let weight = if *face == Face::Bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
            let f = self.dwrite.CreateTextFormat(&HSTRING::from(family), coll.as_ref(), weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, px, &HSTRING::from("en-us"))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f
        };
        self.ui.formats.insert(key, f.clone());
        Ok(f)
    }

    /// Texto de la barra (en la fuente de la interfaz, `px` pixeles). Ancho y alto: los de la
    /// linea, como la mide el navegador.
    pub fn ui_text(&mut self, text: &str, px: f32) -> Option<Sprite> {
        self.ui_text_face(text, px, &Face::Bold)
    }

    /// Texto en otra fuente (ver `Face`).
    pub fn ui_text_face(&mut self, text: &str, px: f32, face: &Face) -> Option<Sprite> {
        let key = UiKey::Text(text.to_string(), (px * 100.0).round() as u32, face.clone());
        if let Some(s) = self.ui.map.get(&key) {
            return Some(*s);
        }
        let fmt = self.ui_format(px, face).ok()?;
        let w16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.dwrite.CreateTextLayout(&w16, &fmt, 4096.0, 1024.0) }.ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.ok()?;
        let lead = 2;
        let w = m.widthIncludingTrailingWhitespace.ceil() as u32 + 2 * lead;
        let h = m.height.ceil() as u32;
        let (x, y) = self.ui.alloc(w, h)?;
        let s = Sprite { x, y, w, h, lead, adv: m.widthIncludingTrailingWhitespace };
        self.ui.map.insert(key, s);
        self.ui.pending.push((s, UiDraw::Text(layout)));
        Some(s)
    }

    /// Icono de `px` pixeles de lado.
    pub fn ui_icon(&mut self, icon: Icon, px: f32) -> Option<Sprite> {
        let key = UiKey::Icon(icon, (px * 100.0).round() as u32);
        if let Some(s) = self.ui.map.get(&key) {
            return Some(*s);
        }
        let n = px.ceil() as u32 + 1;
        let (x, y) = self.ui.alloc(n, n)?;
        let s = Sprite { x, y, w: n, h: n, lead: 0, adv: px };
        self.ui.map.insert(key, s);
        self.ui.pending.push((s, UiDraw::Icon(icon, px)));
        Some(s)
    }

    /// El atlas de la interfaz se lleno en este cuadro: hay que vaciarlo y armar la barra de nuevo.
    pub fn ui_full(&self) -> bool {
        self.ui.full
    }

    pub fn ui_clear(&mut self) {
        self.ui.map.clear();
        self.ui.pending.clear();
        self.ui.shelf = (0, 0, 0);
        self.ui.full = false;
    }

    /// Settings necesita mas lugar en el atlas (textos en dos pesos, nombres de fuentes): mientras
    /// esta abierto el atlas tiene 2048 de lado (16 MB) y al cerrarse vuelve a 1024. Los textos se
    /// dibujan de nuevo cuando se usan.
    pub fn ui_grow(&mut self, big: bool) {
        let want = if big { self.ui.base * 2 } else { self.ui.base };
        if want == self.ui.size {
            return;
        }
        if let Ok((tex, srv, target)) = unsafe { atlas(&self.device, &self.d2d, want) } {
            self.ui._tex = tex;
            self.ui.srv = srv;
            self.ui.target = target;
            self.ui.size = want;
            self.ui_clear();
            // Las fuentes de las familias que se mostraron no hacen falta mas.
            if !big {
                self.ui.formats.retain(|k, _| !matches!(k.1, Face::Family(_)));
            }
        }
    }

    pub(crate) fn ui_rasterize(&mut self) -> Result<()> {
        if self.ui.pending.is_empty() {
            return Ok(());
        }
        unsafe {
            self.d2d.SetTarget(&self.ui.target);
            self.d2d.BeginDraw();
            self.d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let pending = std::mem::take(&mut self.ui.pending);
            for (s, what) in pending {
                let rect = D2D_RECT_F { left: s.x as f32, top: s.y as f32, right: (s.x + s.w) as f32, bottom: (s.y + s.h) as f32 };
                self.d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
                self.d2d.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
                self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                match what {
                    UiDraw::Text(layout) => {
                        let origin = windows_numerics::Vector2 { X: (s.x + s.lead) as f32, Y: s.y as f32 };
                        self.d2d.DrawTextLayout(origin, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                    UiDraw::Icon(icon, px) => {
                        let k = px / 24.0;
                        let m = windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: s.x as f32, M32: s.y as f32 };
                        self.d2d.SetTransform(&m);
                        self.draw_icon(icon);
                    }
                }
                self.d2d.PopAxisAlignedClip();
            }
            self.d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
            self.d2d.EndDraw(None, None)?;
            self.d2d.SetTarget(None);
        }
        self.apply_aa();
        Ok(())
    }

    /// Los trazos de lucide, en su caja de 24.
    unsafe fn draw_icon(&self, icon: Icon) {
        let p = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
        let line = |a: (f32, f32), b: (f32, f32)| self.d2d.DrawLine(p(a.0, a.1), p(b.0, b.1), &self.brush, 2.0, &self.ui.stroke);
        let rrect = |x: f32, y: f32, w: f32, h: f32| {
            let r = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: 2.0, radiusY: 2.0 };
            self.d2d.DrawRoundedRectangle(&r, &self.brush, 2.0, &self.ui.stroke);
        };
        let path = |pts: &[(f32, f32)]| {
            if let Ok(g) = self.ui.factory.CreatePathGeometry() {
                if let Ok(sink) = g.Open() {
                    sink.BeginFigure(p(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
                    for q in &pts[1..] {
                        sink.AddLine(p(q.0, q.1));
                    }
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    self.d2d.DrawGeometry(&g, &self.brush, 2.0, &self.ui.stroke);
                }
            }
        };
        match icon {
            Icon::Menu => {
                line((4.0, 5.0), (20.0, 5.0));
                line((4.0, 12.0), (20.0, 12.0));
                line((4.0, 19.0), (20.0, 19.0));
            }
            Icon::X => {
                line((18.0, 6.0), (6.0, 18.0));
                line((6.0, 6.0), (18.0, 18.0));
            }
            Icon::Plus => {
                line((5.0, 12.0), (19.0, 12.0));
                line((12.0, 5.0), (12.0, 19.0));
            }
            Icon::Minus => line((5.0, 12.0), (19.0, 12.0)),
            Icon::Square => rrect(3.0, 3.0, 18.0, 18.0),
            Icon::Copy => {
                rrect(8.0, 8.0, 14.0, 14.0);
                // M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2
                if let Ok(g) = self.ui.factory.CreatePathGeometry() {
                    if let Ok(sink) = g.Open() {
                        let bz = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| D2D1_BEZIER_SEGMENT { point1: p(a.0, a.1), point2: p(b.0, b.1), point3: p(c.0, c.1) };
                        sink.BeginFigure(p(4.0, 16.0), D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddBezier(&bz((2.9, 16.0), (2.0, 15.1), (2.0, 14.0)));
                        sink.AddLine(p(2.0, 4.0));
                        sink.AddBezier(&bz((2.0, 2.9), (2.9, 2.0), (4.0, 2.0)));
                        sink.AddLine(p(14.0, 2.0));
                        sink.AddBezier(&bz((15.1, 2.0), (16.0, 2.9), (16.0, 4.0)));
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        self.d2d.DrawGeometry(&g, &self.brush, 2.0, &self.ui.stroke);
                    }
                }
            }
            Icon::Terminal => {
                path(&[(7.0, 11.0), (9.0, 9.0), (7.0, 7.0)]);
                line((11.0, 13.0), (15.0, 13.0));
                rrect(3.0, 3.0, 18.0, 18.0);
            }
            Icon::Search => {
                let e = D2D1_ELLIPSE { point: p(11.0, 11.0), radiusX: 8.0, radiusY: 8.0 };
                self.d2d.DrawEllipse(&e, &self.brush, 2.0, &self.ui.stroke);
                line((21.0, 21.0), (16.65, 16.65));
            }
            Icon::ChevronDown => path(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
            Icon::ChevronRight => path(&[(9.0, 18.0), (15.0, 12.0), (9.0, 6.0)]),
            Icon::Check => path(&[(20.0, 6.0), (9.0, 17.0), (4.0, 12.0)]),
            Icon::Reset | Icon::Undo | Icon::Redo => {
                // Un arco de casi toda la vuelta con su flecha (rotate-ccw); Undo / Redo: medio arco.
                let flip = icon == Icon::Redo;
                let fx = |x: f32| if flip { 24.0 - x } else { x };
                if let Ok(g) = self.ui.factory.CreatePathGeometry() {
                    if let Ok(sink) = g.Open() {
                        if icon == Icon::Reset {
                            // M3 12 a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74 L3 8
                            sink.BeginFigure(p(3.0, 12.0), D2D1_FIGURE_BEGIN_HOLLOW);
                            let arc = D2D1_ARC_SEGMENT { point: p(12.0, 3.0), size: D2D_SIZE_F { width: 9.0, height: 9.0 }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, arcSize: D2D1_ARC_SIZE_LARGE };
                            sink.AddArc(&arc);
                            let arc = D2D1_ARC_SEGMENT { point: p(5.26, 5.74), size: D2D_SIZE_F { width: 9.75, height: 9.75 }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL };
                            sink.AddArc(&arc);
                            sink.AddLine(p(3.0, 8.0));
                        } else {
                            sink.BeginFigure(p(fx(4.0), 13.0), D2D1_FIGURE_BEGIN_HOLLOW);
                            let arc = D2D1_ARC_SEGMENT { point: p(fx(20.0), 13.0), size: D2D_SIZE_F { width: 8.0, height: 8.0 }, rotationAngle: 0.0, sweepDirection: if flip { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_CLOCKWISE }, arcSize: D2D1_ARC_SIZE_SMALL };
                            sink.AddArc(&arc);
                        }
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        self.d2d.DrawGeometry(&g, &self.brush, 2.0, &self.ui.stroke);
                    }
                }
                if icon == Icon::Reset {
                    path(&[(3.0, 3.0), (3.0, 8.0), (8.0, 8.0)]);
                } else {
                    path(&[(fx(4.0), 7.0), (fx(4.0), 13.0), (fx(10.0), 13.0)]);
                }
            }
            Icon::Folder => {
                if let Ok(g) = self.ui.factory.CreatePathGeometry() {
                    if let Ok(sink) = g.Open() {
                        sink.BeginFigure(p(4.0, 20.0), D2D1_FIGURE_BEGIN_HOLLOW);
                        for q in [(20.0, 20.0), (22.0, 18.0), (22.0, 8.0), (20.0, 6.0), (12.1, 6.0), (10.0, 3.0), (4.0, 3.0), (2.0, 5.0), (2.0, 18.0)] {
                            sink.AddLine(p(q.0, q.1));
                        }
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        let _ = sink.Close();
                        self.d2d.DrawGeometry(&g, &self.brush, 2.0, &self.ui.stroke);
                    }
                }
            }
            Icon::File => {
                path(&[(14.0, 2.0), (6.0, 2.0), (4.0, 4.0), (4.0, 20.0), (6.0, 22.0), (18.0, 22.0), (20.0, 20.0), (20.0, 8.0), (14.0, 2.0)]);
                path(&[(14.0, 2.0), (14.0, 8.0), (20.0, 8.0)]);
                line((8.0, 13.0), (16.0, 13.0));
                line((8.0, 17.0), (14.0, 17.0));
            }
            Icon::Keyboard => {
                rrect(2.0, 5.0, 20.0, 14.0);
                for x in [6.0, 10.0, 14.0, 18.0] {
                    line((x, 9.0), (x + 0.01, 9.0));
                }
                line((8.0, 15.0), (16.0, 15.0));
            }
            Icon::Settings => {
                // Deslizadores (lucide sliders-horizontal): mas claro a este tamaño que el engranaje.
                line((21.0, 5.0), (14.0, 5.0));
                line((10.0, 5.0), (3.0, 5.0));
                line((21.0, 12.0), (12.0, 12.0));
                line((8.0, 12.0), (3.0, 12.0));
                line((21.0, 19.0), (16.0, 19.0));
                line((12.0, 19.0), (3.0, 19.0));
                line((14.0, 3.0), (14.0, 7.0));
                line((8.0, 10.0), (8.0, 14.0));
                line((16.0, 17.0), (16.0, 21.0));
            }
            Icon::Glyph(c) => self.draw_glyph(c),
        }
    }

    /// Un icono de Symbols Nerd Font Mono que llena la caja de 24 (la Mono los achica al ancho de
    /// una letra: se pide una fuente mas grande).
    unsafe fn draw_glyph(&self, c: char) {
        let coll = self.ui.collection.clone();
        let Ok(fmt) = self.dwrite.CreateTextFormat(&HSTRING::from("Symbols Nerd Font Mono"), coll.as_ref(), DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 36.0, &HSTRING::from("en-us")) else { return };
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let mut b = [0u16; 2];
        let t = c.encode_utf16(&mut b);
        let r = D2D_RECT_F { left: -12.0, top: -12.0, right: 36.0, bottom: 36.0 };
        self.d2d.DrawText(t, &fmt, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    }

    /// Segundo paso: los rectangulos de la interfaz encima de la grilla.
    pub(crate) unsafe fn ui_draw(&mut self, quads: &[Quad]) -> Result<()> {
        if quads.is_empty() {
            return Ok(());
        }
        let n = quads.len();
        let stride = std::mem::size_of::<Quad>();
        if self.ui.quads.as_ref().map(|q| q.2 < n).unwrap_or(true) {
            let cap = n.next_power_of_two().max(64);
            let buf = buffer(&self.device, (cap * stride) as u32, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, stride as u32)?;
            let mut srv = None;
            self.device.CreateShaderResourceView(&buf, None, Some(&mut srv))?;
            self.ui.quads = Some((buf, srv.unwrap(), cap));
        }
        let (qbuf, qsrv, _) = self.ui.quads.as_ref().unwrap();
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(qbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
        std::ptr::copy_nonoverlapping(quads.as_ptr(), map.pData as *mut Quad, n);
        self.ctx.Unmap(qbuf, 0);
        let screen = [self.width as f32, self.height as f32, 0.0, 0.0];
        self.ctx.Map(&self.ui.consts, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
        std::ptr::copy_nonoverlapping(screen.as_ptr(), map.pData as *mut f32, 4);
        self.ctx.Unmap(&self.ui.consts, 0);
        self.ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        self.ctx.VSSetShader(&self.ui.vs, None);
        self.ctx.PSSetShader(&self.ui.ps, None);
        self.ctx.VSSetShaderResources(0, Some(&[Some(qsrv.clone())]));
        self.ctx.PSSetShaderResources(0, Some(&[Some(qsrv.clone()), Some(self.ui.srv.clone())]));
        self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.ui.consts.clone())]));
        self.ctx.VSSetConstantBuffers(0, Some(&[Some(self.ui.consts.clone())]));
        self.ctx.OMSetBlendState(&self.ui.blend, None, 0xFFFF_FFFF);
        self.ctx.DrawInstanced(4, n as u32, 0, 0);
        self.ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        self.ctx.VSSetShaderResources(0, Some(&[None]));
        self.ctx.PSSetShaderResources(0, Some(&[None, None]));
        Ok(())
    }
}
