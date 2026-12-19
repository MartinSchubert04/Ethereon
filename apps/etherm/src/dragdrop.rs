//! Soltar en la terminal lo que se arrastra, como en Windows Terminal: archivos y carpetas del
//! Explorador se escriben donde esta el cursor, cada ruta entre comillas si hace falta y en el
//! formato de la shell de adelante (`quote`), separadas por un espacio y sin espacio al final. El
//! texto (de un navegador, de un editor) y los enlaces se pegan como con Ctrl+V, con los avisos de
//! `[paste]` (paste.rs). Todo pasa por el pegado entre marcas si la aplicacion lo pidio.
//!
//! Cada ventana (la de Etherm o un panel de embed adentro de Ethereon) registra su `IDropTarget` al
//! crearse (`RegisterDragDrop`, con OLE en el hilo de la ventana). Un panel de embed es una ventana
//! hija de la de Ethereon (de otro proceso): OLE busca el destino desde la ventana que esta bajo el
//! mouse hacia arriba, asi que el panel lo recibe antes que el WebView de Ethereon, y en un mosaico
//! lo recibe el panel de abajo del mouse. Sobre la interfaz de Ethereon (o un hueco del panel,
//! `holes`) sigue lo de Ethereon.
//!
//! Con una shell remota adelante (ssh, plink, telnet, mosh, kubectl o docker exec) una ruta de esta
//! PC no le sirve: no se suelta y se avisa. Que corre adelante sale del arbol de procesos de la
//! shell de la pestaña (`front`), bajando solo por shells: lo que corre un programa que no es una
//! (Claude Code y sus bash) no cuenta.
//!
//! Con settings abierto, soltar archivos importa como antes (un esquema, el prompt de oh-my-posh o
//! la imagen o el video del cover, `import_files`).
//!
//! Mientras se arrastra: el cursor de copiar, un borde y una barra arriba a la derecha con lo que va
//! a pasar (en rojo si no se puede), con los colores del tema; y el texto debajo de la imagen que
//! arrastra el Explorador (`DROPDESCRIPTION`, "Insert path in PowerShell").

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use windows::core::{implement, w, Ref};
use windows::Win32::Foundation::{GlobalFree, HGLOBAL, HWND, POINT, POINTL};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{IDropTargetHelper, IShellItemArray, SHCreateShellItemArrayFromDataObject, CFSTR_DROPDESCRIPTION, CLSID_DragDropHelper, DROPDESCRIPTION, DROPIMAGETYPE, DROPIMAGE_COPY, DROPIMAGE_INVALID, DROPIMAGE_NONE, SIGDN_FILESYSPATH};

use crate::config::sections::terminal::DropPaths;
use crate::config::Palette;
use crate::highlight::{tone_color, Tone};
use crate::ui::Quad;
use crate::App;

// --- Que se escribe ---

/// Como se escribe una ruta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quoting {
    /// PowerShell: `'C:\a b\c.txt'` si hace falta, con `'` doble adentro.
    Pwsh,
    /// cmd: `"C:\a b\c.txt"` si hace falta.
    Cmd,
    /// WSL: `'/mnt/c/a b/c.txt'`, siempre entre comillas simples (como Windows Terminal).
    Wsl,
    /// Git Bash y MSYS2: `'/c/a b/c.txt'`.
    Msys,
    /// Cygwin: `'/cygdrive/c/a b/c.txt'`.
    Cygwin,
    /// Lo de Windows Terminal sin traducir: entre comillas dobles si tiene espacios.
    Windows,
}

impl Quoting {
    /// El nombre para el texto de lo que se arrastra ("Insert path in PowerShell").
    fn label(self) -> &'static str {
        match self {
            Quoting::Pwsh => "PowerShell",
            Quoting::Cmd => "cmd",
            Quoting::Wsl => "WSL",
            Quoting::Msys => "Git Bash",
            Quoting::Cygwin => "Cygwin",
            Quoting::Windows => "the terminal",
        }
    }
}

/// Lo que esta adelante en una pestaña.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Front {
    Shell(Quoting),
    /// Un programa que lleva a otra maquina (o a un contenedor): ssh, plink...
    Remote(String),
}

/// PowerShell toma estas como comillas simples (y `“”„` como dobles).
fn single_quote(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}')
}

fn double_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201C}' | '\u{201D}' | '\u{201E}')
}

/// Una ruta como se escribe para `q`.
pub fn quote(path: &str, q: Quoting) -> String {
    match q {
        // Windows Terminal (`pathTranslationStyle` none): solo los espacios piden comillas.
        Quoting::Windows => {
            if path.contains(' ') {
                format!("\"{path}\"")
            } else {
                path.to_string()
            }
        }
        // Los caracteres que `cmd /?` dice que piden comillas en un nombre de archivo.
        Quoting::Cmd => {
            if path.is_empty() || path.chars().any(|c| c.is_whitespace() || "&()[]{}^=;!'+,`~".contains(c)) {
                format!("\"{path}\"")
            } else {
                path.to_string()
            }
        }
        // Entre comillas simples nada se expande ($, `, @); la comilla simple (y sus variantes
        // tipograficas, que PowerShell trata igual) va doble.
        Quoting::Pwsh => {
            let needs = path.is_empty() || path.chars().any(|c| c.is_whitespace() || "`$&(){};,|<>@#".contains(c) || single_quote(c) || double_quote(c));
            if !needs {
                return path.to_string();
            }
            let mut s = String::with_capacity(path.len() + 2);
            s.push('\'');
            for c in path.chars() {
                if single_quote(c) {
                    s.push(c);
                }
                s.push(c);
            }
            s.push('\'');
            s
        }
        // Como Windows Terminal: siempre entre comillas simples, `'` como `'\''`.
        Quoting::Wsl | Quoting::Msys | Quoting::Cygwin => format!("'{}'", posix(path, q).replace('\'', r"'\''")),
    }
}

/// La ruta de Windows en el formato de una shell tipo Linux (como `_translatePathInPlace` de Windows
/// Terminal): barras `/`, `C:` → `/mnt/c` (WSL), `/c` (Git Bash) o `/cygdrive/c`; en WSL,
/// `\\wsl.localhost\Ubuntu\home` → `/home`. Sin el prefijo de rutas largas (`\\?\`), que esas shells
/// no entienden.
fn posix(path: &str, q: Quoting) -> String {
    let p = match path.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_string(),
    };
    let p = p.replace('\\', "/");
    let b = p.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let prefix = match q {
            Quoting::Wsl => "/mnt/",
            Quoting::Cygwin => "/cygdrive/",
            _ => "/",
        };
        return format!("{prefix}{}{}", (b[0] as char).to_ascii_lowercase(), &p[2..]);
    }
    if q == Quoting::Wsl {
        for pre in ["//wsl.localhost/", "//wsl$/"] {
            if p.get(..pre.len()).is_some_and(|h| h.eq_ignore_ascii_case(pre)) {
                return match p[pre.len()..].find('/') {
                    Some(i) => p[pre.len() + i..].to_string(),
                    None => "/".to_string(),
                };
            }
        }
    }
    p
}

/// Varias rutas: separadas por un espacio, sin espacio al final (como Windows Terminal).
pub fn line(paths: &[String], q: Quoting) -> String {
    paths.iter().map(|p| quote(p, q)).collect::<Vec<_>>().join(" ")
}

/// Que es un programa, por su nombre (`pwsh.exe`) y su ruta completa (para saber de que bash se
/// trata). `None`: no es una shell ni un programa remoto.
pub fn classify(name: &str, path: &str) -> Option<Front> {
    let n = name.to_ascii_lowercase();
    let n = n.strip_suffix(".exe").unwrap_or(&n);
    let p = path.to_ascii_lowercase().replace('/', "\\");
    Some(match n {
        "pwsh" | "powershell" => Front::Shell(Quoting::Pwsh),
        "cmd" => Front::Shell(Quoting::Cmd),
        "wsl" | "debian" | "kali" | "arch" | "alpine" => Front::Shell(Quoting::Wsl),
        _ if n.starts_with("ubuntu") || n.starts_with("opensuse") || n.starts_with("fedora") || n.starts_with("oraclelinux") => Front::Shell(Quoting::Wsl),
        // El bash de System32 (y el de WindowsApps) es el de WSL; los demas, de Git, MSYS2 o Cygwin.
        "bash" | "sh" | "zsh" | "fish" | "dash" | "ksh" | "mksh" | "tcsh" => {
            if p.contains(r"\windows\system32\") || p.contains(r"\windowsapps\") {
                Front::Shell(Quoting::Wsl)
            } else if p.contains("cygwin") {
                Front::Shell(Quoting::Cygwin)
            } else {
                Front::Shell(Quoting::Msys)
            }
        }
        "ssh" | "plink" | "telnet" | "mosh" | "mosh-client" | "kubectl" | "oc" | "docker" | "podman" => Front::Remote(n.to_string()),
        _ => return None,
    })
}

/// Un proceso de la foto (`snapshot`). La ruta y el momento en que arranco, solo de los que
/// `classify` reconoce por el nombre.
#[derive(Clone, Debug, Default)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub path: String,
    /// 100 ns desde 1601; 0: no se sabe.
    pub created: u64,
}

/// Lo ultimo de la cadena de shells que arranca en `root` (creado en `root_created`): pwsh → wsl,
/// pwsh → cmd → ssh. Solo se baja por shells; con dos al mismo nivel, la mas nueva. Un hijo creado
/// antes que su padre es de otro proceso que tuvo el mismo pid.
pub fn chain(root: u32, root_created: u64, procs: &[Proc]) -> Option<Front> {
    let mut best: Option<(usize, u64, Front)> = None;
    let mut seen = HashSet::from([root]);
    let mut stack = vec![(root, 0usize, root_created)];
    while let Some((pid, depth, born)) = stack.pop() {
        for p in procs.iter().filter(|p| p.ppid == pid) {
            if (born != 0 && p.created != 0 && p.created < born) || !seen.insert(p.pid) {
                continue;
            }
            let Some(f) = classify(&p.name, &p.path) else { continue };
            let d = depth + 1;
            if best.as_ref().is_none_or(|(bd, bt, _)| d > *bd || (d == *bd && p.created > *bt)) {
                best = Some((d, p.created, f.clone()));
            }
            if matches!(f, Front::Shell(_)) {
                stack.push((p.pid, d, p.created));
            }
        }
    }
    best.map(|b| b.2)
}

/// Lo que esta adelante en la pestaña de `shell` (su proceso: `pid`).
pub fn front(shell: &crate::pty::Shell, pid: Option<u32>) -> Front {
    let name = shell.program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let root = classify(&name, &shell.program.to_string_lossy()).unwrap_or(Front::Shell(Quoting::Windows));
    // La pestaña ya es remota (un perfil `ssh lab`): no hace falta mirar mas.
    let Some(pid) = pid.filter(|_| matches!(root, Front::Shell(_))) else { return root };
    let (procs, root_created) = snapshot(pid);
    chain(pid, root_created, &procs).unwrap_or(root)
}

/// Los procesos de Windows (con ruta y fecha los que pueden ser una shell) y cuando arranco `root`.
fn snapshot(root: u32) -> (Vec<Proc>, u64) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return (out, 0) };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            // Con el nombre basta para descartar casi todos; los que quedan se abren.
            let mut p = Proc { pid: e.th32ProcessID, ppid: e.th32ParentProcessID, name, ..Default::default() };
            if classify(&p.name, "").is_some() {
                (p.path, p.created) = details(p.pid);
            }
            out.push(p);
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    (out, details(root).1)
}

/// La ruta completa de un proceso y cuando arranco (vacia y 0 si no se puede abrir).
fn details(pid: u32) -> (String, u64) {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return (String::new(), 0) };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let path = if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() };
        let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let created = if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() { ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64 } else { 0 };
        let _ = CloseHandle(h);
        (path, created)
    }
}

// --- Lo que trae el arrastre ---

/// Lo que se arrastra.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payload {
    Files(Vec<String>),
    Text(String),
    Nothing,
}

/// Las rutas de un `DROPFILES` (`CF_HDROP`): el encabezado de 20 bytes dice donde empieza la lista
/// (terminada en dos nulos) y si es UTF-16.
pub fn parse_hdrop(b: &[u8]) -> Vec<String> {
    let u32_at = |i: usize| b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    let (Some(start), Some(wide)) = (u32_at(0), u32_at(16)) else { return Vec::new() };
    let Some(list) = b.get(start as usize..) else { return Vec::new() };
    let mut out = Vec::new();
    if wide != 0 {
        let units: Vec<u16> = list.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        for s in units.split(|&u| u == 0) {
            if s.is_empty() {
                break;
            }
            out.push(String::from_utf16_lossy(s));
        }
    } else {
        for s in list.split(|&u| u == 0) {
            if s.is_empty() {
                break;
            }
            out.push(String::from_utf8_lossy(s).into_owned());
        }
    }
    out
}

/// Los bytes de un formato del arrastre, si lo trae en memoria (`TYMED_HGLOBAL`).
fn global(d: &IDataObject, cf: u16) -> Option<Vec<u8>> {
    let fmt = FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    unsafe {
        if d.QueryGetData(&fmt).is_err() {
            return None;
        }
        let mut m: STGMEDIUM = d.GetData(&fmt).ok()?;
        let mut out = None;
        if m.tymed == TYMED_HGLOBAL.0 as u32 {
            let h = m.u.hGlobal;
            let p = GlobalLock(h) as *const u8;
            if !p.is_null() {
                out = Some(std::slice::from_raw_parts(p, GlobalSize(h)).to_vec());
                let _ = GlobalUnlock(h);
            }
        }
        ReleaseStgMedium(&mut m);
        out
    }
}

/// Texto UTF-16 hasta el primer nulo.
fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// Los elementos del shell que tienen ruta en el disco (lo que no trae `CF_HDROP`).
fn shell_items(d: &IDataObject) -> Option<Vec<String>> {
    unsafe {
        let items: IShellItemArray = SHCreateShellItemArrayFromDataObject(d).ok()?;
        let mut out = Vec::new();
        for i in 0..items.GetCount().ok()? {
            let Ok(item) = items.GetItemAt(i) else { continue };
            if let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                out.push(p.to_string().unwrap_or_default());
                CoTaskMemFree(Some(p.0 as *const _));
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

/// Lo que trae el arrastre. Primero los archivos: una aplicacion que ofrece un archivo y tambien su
/// texto (un editor, un navegador con una imagen) da la ruta, entre comillas para la shell. Despues
/// el texto, y si no hay, el enlace (`UniformResourceLocatorW`).
pub fn read(d: &IDataObject) -> Payload {
    let files = global(d, CF_HDROP.0).map(|b| parse_hdrop(&b)).filter(|f| !f.is_empty()).or_else(|| shell_items(d));
    if let Some(f) = files {
        return Payload::Files(f);
    }
    let url = unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) } as u16;
    for cf in [CF_UNICODETEXT.0, url] {
        if let Some(t) = global(d, cf).map(|b| utf16(&b)).filter(|t| !t.is_empty()) {
            return Payload::Text(t);
        }
    }
    Payload::Nothing
}

// --- Lo que hace la ventana ---

/// Lo que pasaria al soltar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Settings abierto: importar (esquema, prompt, cover).
    Import,
    Paths(Quoting),
    Text,
    /// Archivos sobre una shell remota.
    Remote,
    /// Nada (apagado, la shell termino, nada que soltar).
    Refuse,
}

/// Un arrastre encima de la ventana.
pub struct Drag {
    pub plan: Plan,
    /// La barra de arriba a la derecha (y el texto debajo de la imagen del Explorador).
    pub label: String,
    /// Para el texto del Explorador: "PowerShell" en "Insert path in PowerShell".
    insert: String,
}

impl Drag {
    pub fn ok(&self) -> bool {
        !matches!(self.plan, Plan::Remote | Plan::Refuse)
    }

    /// La barra de arriba a la derecha: el texto y si se puede soltar. Nada al importar (settings
    /// abierto tapa esa parte) ni cuando no hay nada que decir.
    pub fn bar(&self) -> Option<(&str, bool)> {
        (!self.label.is_empty() && self.plan != Plan::Import).then_some((self.label.as_str(), self.ok()))
    }
}

/// Lo que se haria con `p`, sin mirar la ventana (para las pruebas).
pub fn plan(p: &Payload, settings_open: bool, mode: DropPaths, exited: bool, front: impl FnOnce() -> Front) -> Plan {
    match p {
        Payload::Nothing => Plan::Refuse,
        Payload::Files(_) if settings_open => Plan::Import,
        _ if settings_open || mode == DropPaths::Off || exited => Plan::Refuse,
        Payload::Text(_) => Plan::Text,
        Payload::Files(_) => match front() {
            Front::Remote(_) => Plan::Remote,
            Front::Shell(_) if mode == DropPaths::Windows => Plan::Paths(Quoting::Windows),
            Front::Shell(q) => Plan::Paths(q),
        },
    }
}

/// El texto de la barra.
fn label(plan: &Plan, p: &Payload) -> (String, String) {
    let n = match p {
        Payload::Files(f) => f.len(),
        _ => 0,
    };
    match plan {
        Plan::Import => ("Import into Settings".into(), String::new()),
        Plan::Paths(q) => (if n == 1 { "Insert path".to_string() } else { format!("Insert {n} paths") }, q.label().to_string()),
        Plan::Text => ("Paste text".into(), String::new()),
        Plan::Remote => ("Local files can't be dropped on a remote shell".into(), String::new()),
        Plan::Refuse => (String::new(), String::new()),
    }
}

impl App {
    /// Algo entro arrastrado a la ventana: que pasaria al soltarlo.
    pub(crate) fn drag_enter(&mut self, p: &Payload) -> bool {
        let t = self.tab();
        let plan = plan(p, self.drawer.is_some(), self.cfg.paste.drop, t.exited.is_some(), || front(&t.shell, t.pty.pid()));
        let (label, insert) = label(&plan, p);
        if crate::test_mode() {
            eprintln!("dragdrop: enter {plan:?}");
        }
        self.drag = Some(Drag { plan, label, insert });
        self.render();
        self.drag.as_ref().is_some_and(|d| d.ok())
    }

    pub(crate) fn drag_leave(&mut self) {
        if self.drag.take().is_some() {
            self.render();
        }
    }

    /// Se solto `p`. `true`: se uso.
    pub(crate) fn drag_drop(&mut self, p: Payload) -> bool {
        let Some(d) = self.drag.take() else { return false };
        let used = match (d.plan, p) {
            (Plan::Import, Payload::Files(f)) => {
                self.import_files(&f.iter().map(PathBuf::from).collect::<Vec<_>>());
                true
            }
            (Plan::Paths(q), Payload::Files(f)) => {
                let text = line(&f, q);
                if crate::test_mode() {
                    eprintln!("dragdrop: typed {text}");
                }
                if !self.search_paste(&text) {
                    self.paste_now(&text);
                }
                true
            }
            (Plan::Text, Payload::Text(t)) => {
                if !self.search_paste(&t) {
                    self.paste_text(t);
                }
                true
            }
            _ => false,
        };
        self.render();
        used
    }

    /// El borde que marca la terminal mientras se arrastra encima (`panel`: x0 y0 x1 y1).
    pub(crate) fn drag_quad(&self, panel: [f32; 4], pal: &Palette) -> Option<Quad> {
        let d = self.drag.as_ref().filter(|d| d.plan != Plan::Refuse && d.plan != Plan::Import && self.drawer.is_none())?;
        let c = if d.ok() { pal.accent } else { tone_color(Tone::Red, pal, &[None; 7]) };
        let s = self.dpi as f32 / 96.0;
        let inset = (2.0 * s).round();
        let [x0, y0, x1, y1] = panel;
        Some(Quad { rect: [x0 + inset, y0 + inset, x1 - inset, y1 - inset], fill: (0x14 << 24) | (c & 0xFF_FFFF), border: (0xC0 << 24) | (c & 0xFF_FFFF), border_w: (2.0 * s).round().max(1.0), radius: 6.0 * s, ..Default::default() })
    }
}

// --- OLE ---

thread_local! {
    /// Los destinos registrados de las ventanas de este hilo (para sacarlos al cerrarlas).
    static TARGETS: RefCell<HashMap<isize, IDropTarget>> = RefCell::new(HashMap::new());
    static OLE: Cell<bool> = const { Cell::new(false) };
}

/// La ventana acepta lo que se suelta en ella. En su hilo, al crearla.
pub fn register(hwnd: HWND) {
    let t0 = std::time::Instant::now();
    if !OLE.with(|o| o.replace(true)) {
        // El hilo ya tiene COM (STA, `run`); OLE ademas, para arrastrar y soltar.
        let _ = unsafe { OleInitialize(None) };
    }
    let t: IDropTarget = Target { hwnd: hwnd.0 as isize, helper: RefCell::new(None), data: RefCell::new(None), ok: Cell::new(false) }.into();
    match unsafe { RegisterDragDrop(hwnd, &t) } {
        Ok(()) => {
            TARGETS.with(|m| m.borrow_mut().insert(hwnd.0 as isize, t));
            if crate::test_mode() {
                eprintln!("dragdrop: registered in {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
            }
        }
        Err(e) if crate::test_mode() => eprintln!("dragdrop: RegisterDragDrop: {e}"),
        Err(_) => {}
    }
}

/// Antes de destruir la ventana (OLE se quedaria con el destino para siempre).
pub fn revoke(hwnd: HWND) {
    if TARGETS.with(|m| m.borrow_mut().remove(&(hwnd.0 as isize))).is_some() {
        let _ = unsafe { RevokeDragDrop(hwnd) };
    }
}

/// El efecto que se ofrece: copiar (el cursor con +), o enlazar si el origen no deja copiar.
fn effect(allowed: DROPEFFECT, ok: bool) -> DROPEFFECT {
    if !ok {
        DROPEFFECT_NONE
    } else if allowed.0 & DROPEFFECT_COPY.0 != 0 {
        DROPEFFECT_COPY
    } else if allowed.0 & DROPEFFECT_LINK.0 != 0 {
        DROPEFFECT_LINK
    } else {
        DROPEFFECT_NONE
    }
}

/// El texto debajo de la imagen que arrastra el Explorador ("Insert path in %1"). `None`: el de
/// siempre.
fn describe(d: &IDataObject, what: Option<(DROPIMAGETYPE, &str, &str)>) {
    // DROPDESCRIPTION es `packed`: los textos se arman aparte y se copian enteros.
    let text = |s: &str| {
        let mut a = [0u16; 260];
        for (i, u) in s.encode_utf16().take(259).enumerate() {
            a[i] = u;
        }
        a
    };
    let dd = match what {
        Some((kind, msg, insert)) => DROPDESCRIPTION { r#type: kind, szMessage: text(msg), szInsert: text(insert) },
        None => DROPDESCRIPTION { r#type: DROPIMAGE_INVALID, ..Default::default() },
    };
    unsafe {
        let cf = RegisterClipboardFormatW(CFSTR_DROPDESCRIPTION) as u16;
        let fmt = FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let size = std::mem::size_of::<DROPDESCRIPTION>();
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, size) else { return };
        let p = GlobalLock(h) as *mut DROPDESCRIPTION;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return;
        }
        p.write(dd);
        let _ = GlobalUnlock(h);
        let m = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
        // Con `fRelease` el que recibe se queda con la memoria; si no la toma, se libera aca.
        if d.SetData(&fmt, &m, true).is_err() {
            let _ = GlobalFree(Some(h));
        }
    }
}

/// Lo que recibe OLE para una ventana. Atiende en el hilo de la ventana (un STA): las llamadas de
/// otro proceso llegan como mensajes.
#[implement(IDropTarget)]
struct Target {
    hwnd: isize,
    /// La imagen que arrastra el Explorador, dibujada encima de esta ventana.
    helper: RefCell<Option<IDropTargetHelper>>,
    /// Lo que se esta arrastrando (para cambiarle el texto de abajo).
    data: RefCell<Option<IDataObject>>,
    ok: Cell<bool>,
}

impl Target {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn helper(&self) -> Option<IDropTargetHelper> {
        let mut h = self.helper.borrow_mut();
        if h.is_none() {
            *h = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        }
        h.clone()
    }
}

/// El arrastre termino sin soltar aca: el borde se va. Con la app ocupada, un momento despues (si
/// no, quedaria dibujado).
fn leave(hwnd: HWND) {
    if crate::with_app_for(hwnd, |a| a.drag_leave()).is_none() {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(hwnd), crate::WM_DRAG_END, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
        }
    }
}

fn point(pt: &POINTL) -> POINT {
    POINT { x: pt.x, y: pt.y }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, pdweffect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let allowed = unsafe { *pdweffect };
        let mut out = DROPEFFECT_NONE;
        if let Some(d) = data.as_ref() {
            let p = read(d);
            // Lo que va a otro proceso (el texto del Explorador) fuera de la app: una llamada de COM
            // atiende mensajes mientras espera, y la app ocupada los perderia.
            let got = crate::with_app_for(self.hwnd(), |a| {
                let ok = a.drag_enter(&p);
                a.drag.as_ref().map(|g| (ok, g.plan.clone(), g.label.clone(), g.insert.clone()))
            })
            .flatten();
            let ok = got.as_ref().is_some_and(|g| g.0);
            if let Some((ok, plan, label, insert)) = got {
                let kind = if ok { DROPIMAGE_COPY } else { DROPIMAGE_NONE };
                match plan {
                    Plan::Paths(_) => describe(d, Some((kind, &format!("{label} in %1"), &insert))),
                    Plan::Refuse => describe(d, None),
                    _ => describe(d, Some((kind, &label, ""))),
                }
            }
            self.ok.set(ok);
            out = effect(allowed, ok);
            *self.data.borrow_mut() = Some(d.clone());
            if let Some(h) = self.helper() {
                let _ = unsafe { h.DragEnter(self.hwnd(), d, &point(pt), out) };
            }
        }
        unsafe { *pdweffect = out };
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, pdweffect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let out = effect(unsafe { *pdweffect }, self.ok.get());
        if let Some(h) = self.helper.borrow().as_ref() {
            let _ = unsafe { h.DragOver(&point(pt), out) };
        }
        unsafe { *pdweffect = out };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if let Some(h) = self.helper.borrow().as_ref() {
            let _ = unsafe { h.DragLeave() };
        }
        if let Some(d) = self.data.borrow_mut().take() {
            describe(&d, None);
        }
        leave(self.hwnd());
        Ok(())
    }

    fn Drop(&self, data: Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, pdweffect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let mut out = effect(unsafe { *pdweffect }, self.ok.get());
        self.data.borrow_mut().take();
        if let Some(h) = self.helper.borrow().as_ref() {
            if let Some(d) = data.as_ref() {
                let _ = unsafe { h.Drop(d, &point(pt), out) };
            }
        }
        let used = match data.as_ref() {
            Some(d) if out != DROPEFFECT_NONE => {
                let p = read(d);
                crate::with_app_for(self.hwnd(), |a| a.drag_drop(p)).unwrap_or_else(|| {
                    leave(self.hwnd());
                    false
                })
            }
            _ => {
                leave(self.hwnd());
                false
            }
        };
        if !used {
            out = DROPEFFECT_NONE;
        } else {
            activate(self.hwnd());
        }
        unsafe { *pdweffect = out };
        Ok(())
    }
}

/// Despues de soltar, la terminal queda adelante con el foco (como Windows Terminal): lo proximo que
/// se escribe sigue a la ruta. En un panel de embed, la ventana de Ethereon adelante y el foco al
/// panel un momento despues (`focus_after_drop`), cuando Ethereon ya atendio su activacion; el panel
/// avisa `focus` como con un clic. Las ventanas de prueba nunca se traen al frente.
fn activate(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, SetForegroundWindow, SetTimer, GA_ROOT};
    if crate::test_mode() {
        return;
    }
    unsafe {
        if crate::embed::active() {
            let _ = SetForegroundWindow(GetAncestor(hwnd, GA_ROOT));
            let _ = SetTimer(Some(hwnd), crate::TIMER_DROP_FOCUS, 60, None);
        } else {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// `TIMER_DROP_FOCUS` de un panel: el foco, si la ventana de Ethereon quedo activa y no lo tiene.
pub fn focus_after_drop(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, SetFocus};
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, IsWindowVisible, KillTimer, GA_ROOT};
    unsafe {
        let _ = KillTimer(Some(hwnd), crate::TIMER_DROP_FOCUS);
        if GetActiveWindow() == GetAncestor(hwnd, GA_ROOT) && GetFocus() != hwnd && IsWindowVisible(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
        }
    }
}

// --- Prueba (`ETHERM_TEST=1`, WM_TEST 8) ---

/// Como soltar algo en la ventana, sin el mouse: arma lo que arrastraria el Explorador o un
/// navegador segun el archivo de `ETHERM_TEST_DROP` (se lee en cada prueba; cada linea `file:<ruta>`
/// o `text:<texto>`) y llama al destino que la ventana registro en OLE. `mode`: 0 entrar y soltar,
/// 1 solo entrar (para ver el borde), 2 salir.
pub fn test(hwnd: HWND, mode: isize) {
    use windows::Win32::Foundation::DRAGDROP_E_ALREADYREGISTERED;
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let Some(t) = TARGETS.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned()) else {
        eprintln!("dragdrop: test: not registered");
        return;
    };
    // Registrado en OLE: registrar otro falla.
    let probe: IDropTarget = Target { hwnd: 0, helper: RefCell::new(None), data: RefCell::new(None), ok: Cell::new(false) }.into();
    let again = unsafe { RegisterDragDrop(hwnd, &probe) };
    eprintln!("dragdrop: test: registered with OLE: {}", again.as_ref().err().is_some_and(|e| e.code() == DRAGDROP_E_ALREADYREGISTERED));
    if again.is_ok() {
        let _ = unsafe { RevokeDragDrop(hwnd) };
        let _ = unsafe { RegisterDragDrop(hwnd, &t) };
    }
    let pt = unsafe {
        let mut rc = Default::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let mut pt = POINT { x: (rc.right - rc.left) / 2, y: (rc.bottom - rc.top) / 2 };
        let _ = ClientToScreen(hwnd, &mut pt);
        pt
    };
    let ptl = POINTL { x: pt.x, y: pt.y };
    if mode == 2 {
        let _ = unsafe { t.DragLeave() };
        return;
    }
    let Some(d) = test_data() else {
        eprintln!("dragdrop: test: no data");
        return;
    };
    unsafe {
        let mut e = DROPEFFECT_COPY | DROPEFFECT_LINK | windows::Win32::System::Ole::DROPEFFECT_MOVE;
        let _ = t.DragEnter(&d, MODIFIERKEYS_FLAGS(0), ptl, &mut e);
        eprintln!("dragdrop: test: enter effect {}", e.0);
        let mut e = DROPEFFECT_COPY | DROPEFFECT_LINK | windows::Win32::System::Ole::DROPEFFECT_MOVE;
        let _ = t.DragOver(MODIFIERKEYS_FLAGS(0), ptl, &mut e);
        if mode == 1 {
            return;
        }
        let mut e = DROPEFFECT_COPY | DROPEFFECT_LINK | windows::Win32::System::Ole::DROPEFFECT_MOVE;
        if t.Drop(&d, MODIFIERKEYS_FLAGS(0), ptl, &mut e).is_ok() {
            eprintln!("dragdrop: test: drop effect {}", e.0);
        }
    }
}

/// Un objeto de datos como el del Explorador (el del shell, con la lista de elementos: da
/// `CF_HDROP`) o con texto.
fn test_data() -> Option<IDataObject> {
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHCreateDataObject, SHCreateShellItemArrayFromIDLists, BHID_DataObject};
    let spec = std::fs::read_to_string(std::env::var_os("ETHERM_TEST_DROP")?).ok()?;
    let files: Vec<&str> = spec.lines().filter_map(|l| l.strip_prefix("file:")).collect();
    let text: Vec<&str> = spec.lines().filter_map(|l| l.strip_prefix("text:")).collect();
    unsafe {
        if !files.is_empty() {
            // El de la carpeta (`GetUIObjectOf`), el mismo que arrastra el Explorador.
            let pidls: Vec<*mut ITEMIDLIST> = files.iter().map(|f| ILCreateFromPathW(&windows::core::HSTRING::from(*f))).filter(|p| !p.is_null()).collect();
            let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
            let d: Option<IDataObject> = SHCreateShellItemArrayFromIDLists(&list).and_then(|a| a.BindToHandler(None, &BHID_DataObject)).ok();
            for p in pidls {
                ILFree(Some(p));
            }
            return d;
        }
        let d: IDataObject = SHCreateDataObject(None, None, None).ok()?;
        let units: Vec<u16> = text.join("\n").encode_utf16().chain([0]).collect();
        let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).ok()?;
        let p = GlobalLock(h) as *mut u16;
        std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
        let _ = GlobalUnlock(h);
        let fmt = FORMATETC { cfFormat: CF_UNICODETEXT.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let m = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
        d.SetData(&fmt, &m, true).ok()?;
        Some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell() {
        let q = Quoting::Pwsh;
        assert_eq!(quote(r"C:\Users\me\file.txt", q), r"C:\Users\me\file.txt");
        assert_eq!(quote(r"C:\a b\c.txt", q), r"'C:\a b\c.txt'");
        // La comilla simple va doble, tambien las tipograficas (PowerShell las trata igual).
        assert_eq!(quote(r"C:\it's\x.txt", q), r"'C:\it''s\x.txt'");
        assert_eq!(quote("C:\\it\u{2019}s.txt", q), "'C:\\it\u{2019}\u{2019}s.txt'");
        // $, `, & y los parentesis tambien: entre comillas simples no se expanden.
        for p in [r"C:\$env\x", r"C:\a`b", r"C:\R&D", r"C:\Program Files (x86)", r"C:\a;b", r"C:\a,b", r"C:\@x", r"C:\#1", r"C:\{x}"] {
            let s = quote(p, q);
            assert!(s.starts_with('\'') && s.ends_with('\''), "{p} -> {s}");
        }
        assert_eq!(quote(r"C:\Ünïcödé\日本語.txt", q), r"C:\Ünïcödé\日本語.txt");
        assert_eq!(quote(r"C:\naïve folder\😀.png", q), r"'C:\naïve folder\😀.png'");
        assert_eq!(quote(r"\\server\share\a b", q), r"'\\server\share\a b'");
        assert_eq!(quote(r"\\server\share\x", q), r"\\server\share\x");
        assert_eq!(quote(r"\\?\C:\very\long", q), r"\\?\C:\very\long");
        // Los corchetes no cambian como se lee la linea (son comodines de -Path, no de la sintaxis).
        assert_eq!(quote(r"C:\a[1].txt", q), r"C:\a[1].txt");
    }

    #[test]
    fn cmd_and_windows() {
        assert_eq!(quote(r"C:\a b\c.txt", Quoting::Cmd), r#""C:\a b\c.txt""#);
        assert_eq!(quote(r"C:\R&D\x", Quoting::Cmd), r#""C:\R&D\x""#);
        assert_eq!(quote(r"C:\a^b", Quoting::Cmd), r#""C:\a^b""#);
        assert_eq!(quote(r"C:\plain.txt", Quoting::Cmd), r"C:\plain.txt");
        assert_eq!(quote(r"\\server\share\a b", Quoting::Cmd), r#""\\server\share\a b""#);
        // Windows Terminal: comillas dobles solo con espacios.
        assert_eq!(quote(r"C:\a b", Quoting::Windows), r#""C:\a b""#);
        assert_eq!(quote(r"C:\R&D", Quoting::Windows), r"C:\R&D");
    }

    #[test]
    fn posix_shells() {
        assert_eq!(quote(r"C:\Users\me\a b.txt", Quoting::Wsl), "'/mnt/c/Users/me/a b.txt'");
        assert_eq!(quote(r"D:\x", Quoting::Wsl), "'/mnt/d/x'");
        assert_eq!(quote(r"C:\Users\me\x", Quoting::Msys), "'/c/Users/me/x'");
        assert_eq!(quote(r"C:\Users\me\x", Quoting::Cygwin), "'/cygdrive/c/Users/me/x'");
        assert_eq!(quote(r"C:\it's", Quoting::Wsl), r"'/mnt/c/it'\''s'");
        assert_eq!(quote(r"C:\", Quoting::Wsl), "'/mnt/c/'");
        // Los archivos de la distribucion: su ruta de Linux.
        assert_eq!(quote(r"\\wsl.localhost\Ubuntu-24.04\home\me\x.sh", Quoting::Wsl), "'/home/me/x.sh'");
        assert_eq!(quote(r"\\wsl$\Ubuntu", Quoting::Wsl), "'/'");
        assert_eq!(quote(r"\\WSL.LOCALHOST\Debian\etc", Quoting::Wsl), "'/etc'");
        assert_eq!(quote(r"\\server\share\a b", Quoting::Wsl), "'//server/share/a b'");
        assert_eq!(quote(r"\\server\share\x", Quoting::Msys), "'//server/share/x'");
        // Sin el prefijo de rutas largas.
        assert_eq!(quote(r"\\?\C:\very\long\path", Quoting::Wsl), "'/mnt/c/very/long/path'");
        assert_eq!(quote(r"\\?\UNC\server\share\x", Quoting::Msys), "'//server/share/x'");
        assert_eq!(quote("C:\\日本\\ü.txt", Quoting::Wsl), "'/mnt/c/日本/ü.txt'");
        let long = format!(r"C:\{}\end.txt", "d".repeat(300));
        assert_eq!(quote(&long, Quoting::Msys), format!("'/c/{}/end.txt'", "d".repeat(300)));
    }

    #[test]
    fn several() {
        let f = vec![r"C:\a b.txt".to_string(), r"C:\c.txt".to_string(), r"D:\folder".to_string()];
        assert_eq!(line(&f, Quoting::Pwsh), r"'C:\a b.txt' C:\c.txt D:\folder");
        assert_eq!(line(&f, Quoting::Wsl), "'/mnt/c/a b.txt' '/mnt/c/c.txt' '/mnt/d/folder'");
        assert_eq!(line(&f, Quoting::Windows), r#""C:\a b.txt" C:\c.txt D:\folder"#);
        assert_eq!(line(&f[1..2], Quoting::Cmd), r"C:\c.txt");
    }

    #[test]
    fn programs() {
        assert_eq!(classify("pwsh.exe", r"C:\Program Files\PowerShell\7\pwsh.exe"), Some(Front::Shell(Quoting::Pwsh)));
        assert_eq!(classify("PowerShell.EXE", ""), Some(Front::Shell(Quoting::Pwsh)));
        assert_eq!(classify("cmd.exe", ""), Some(Front::Shell(Quoting::Cmd)));
        assert_eq!(classify("wsl.exe", ""), Some(Front::Shell(Quoting::Wsl)));
        assert_eq!(classify("ubuntu2404.exe", ""), Some(Front::Shell(Quoting::Wsl)));
        assert_eq!(classify("bash.exe", r"C:\Program Files\Git\usr\bin\bash.exe"), Some(Front::Shell(Quoting::Msys)));
        assert_eq!(classify("bash.exe", r"C:\Windows\System32\bash.exe"), Some(Front::Shell(Quoting::Wsl)));
        assert_eq!(classify("bash.exe", r"C:\cygwin64\bin\bash.exe"), Some(Front::Shell(Quoting::Cygwin)));
        assert_eq!(classify("ssh.exe", r"C:\Windows\System32\OpenSSH\ssh.exe"), Some(Front::Remote("ssh".into())));
        assert_eq!(classify("plink.exe", ""), Some(Front::Remote("plink".into())));
        assert_eq!(classify("node.exe", ""), None);
        assert_eq!(classify("claude.exe", ""), None);
        assert_eq!(classify("conhost.exe", ""), None);
    }

    fn p(pid: u32, ppid: u32, name: &str, created: u64) -> Proc {
        Proc { pid, ppid, name: name.into(), path: String::new(), created }
    }

    #[test]
    fn what_is_in_front() {
        // pwsh (10) → ssh: remota.
        assert_eq!(chain(10, 5, &[p(11, 10, "ssh.exe", 6), p(12, 11, "conhost.exe", 7)]), Some(Front::Remote("ssh".into())));
        // pwsh → wsl; pwsh → cmd → ssh: la ultima de la cadena.
        assert_eq!(chain(10, 5, &[p(11, 10, "wsl.exe", 6)]), Some(Front::Shell(Quoting::Wsl)));
        assert_eq!(chain(10, 5, &[p(11, 10, "cmd.exe", 6), p(12, 11, "ssh.exe", 7)]), Some(Front::Remote("ssh".into())));
        // Claude Code (node) corriendo bash y docker: no cuenta, sigue siendo la pwsh de la pestaña.
        assert_eq!(chain(10, 5, &[p(11, 10, "node.exe", 6), p(12, 11, "bash.exe", 7), p(13, 12, "docker.exe", 8)]), None);
        // Un proceso que heredo el pid de un padre que ya no esta (creado antes que la shell).
        assert_eq!(chain(10, 5, &[p(11, 10, "ssh.exe", 3)]), None);
        // Dos al mismo nivel: la mas nueva.
        assert_eq!(chain(10, 5, &[p(11, 10, "cmd.exe", 9), p(12, 10, "wsl.exe", 6)]), Some(Front::Shell(Quoting::Cmd)));
        // Un ciclo de pids no cuelga.
        assert_eq!(chain(10, 0, &[p(11, 10, "cmd.exe", 0), p(10, 11, "cmd.exe", 0)]), Some(Front::Shell(Quoting::Cmd)));
    }

    #[test]
    fn hdrop() {
        // DROPFILES: pFiles = 20, pt, fNC, fWide = 1; despues la lista UTF-16 con dos nulos.
        let mut b = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
        for s in [r"C:\a b.txt", "C:\\ü\\日本.png"] {
            for u in s.encode_utf16().chain([0]) {
                b.extend_from_slice(&u.to_le_bytes());
            }
        }
        b.extend_from_slice(&[0, 0]);
        assert_eq!(parse_hdrop(&b), vec![r"C:\a b.txt".to_string(), "C:\\ü\\日本.png".to_string()]);
        // ANSI.
        let mut a = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        a.extend_from_slice(b"C:\\x.txt\0\0");
        assert_eq!(parse_hdrop(&a), vec![r"C:\x.txt".to_string()]);
        assert!(parse_hdrop(&[1, 2]).is_empty());
        assert!(parse_hdrop(&[200, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]).is_empty());
    }

    #[test]
    fn plans() {
        let files = Payload::Files(vec![r"C:\x".into()]);
        let text = Payload::Text("hello".into());
        let pwsh = || Front::Shell(Quoting::Pwsh);
        assert_eq!(plan(&files, false, DropPaths::Auto, false, pwsh), Plan::Paths(Quoting::Pwsh));
        assert_eq!(plan(&files, false, DropPaths::Windows, false, || Front::Shell(Quoting::Wsl)), Plan::Paths(Quoting::Windows));
        assert_eq!(plan(&files, false, DropPaths::Auto, false, || Front::Remote("ssh".into())), Plan::Remote);
        // El texto va a una shell remota igual (es texto).
        assert_eq!(plan(&text, false, DropPaths::Auto, false, || Front::Remote("ssh".into())), Plan::Text);
        assert_eq!(plan(&files, false, DropPaths::Off, false, pwsh), Plan::Refuse);
        assert_eq!(plan(&text, false, DropPaths::Off, false, pwsh), Plan::Refuse);
        assert_eq!(plan(&files, false, DropPaths::Auto, true, pwsh), Plan::Refuse);
        // Settings abierto: importar archivos (tambien con la opcion apagada), el texto no.
        assert_eq!(plan(&files, true, DropPaths::Off, false, pwsh), Plan::Import);
        assert_eq!(plan(&text, true, DropPaths::Auto, false, pwsh), Plan::Refuse);
        assert_eq!(plan(&Payload::Nothing, false, DropPaths::Auto, false, pwsh), Plan::Refuse);
    }
}
