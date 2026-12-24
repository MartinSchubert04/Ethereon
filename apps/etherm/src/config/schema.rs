//! El registro de opciones: cada opcion de `etherm.toml` se declara una sola vez, con el macro
//! `settings!`, en el archivo de su seccion (`sections/*.rs`). De esa declaracion salen el campo
//! tipado de `Config`, su valor por defecto, como se lee y se escribe en el TOML, la fila de la
//! interfaz de settings (etiqueta, ayuda, tipo de control), la busqueda, `--print-config` y que hay
//! que rehacer cuando cambia (`Apply`).
//!
//! ```ignore
//! settings! {
//!     /// [font]
//!     pub struct Font in font, section Font {
//!         size: Auto<f32> = Auto::Preset, Kind::Float { min: 5.0, max: 72.0, step: 0.5, unit: "pt" }, apply FONT | GRID,
//!             "Size", "Points. Ctrl + / Ctrl - zoom on top of this.";
//!     }
//! }
//! ```
//!
//! - `in font`: el campo de `Config` (y la tabla del TOML). `as "highlight.groups"` cambia la tabla
//!   (`as ""`: la opcion va en la raiz, su clave es el nombre del campo).
//! - el tipo tiene que implementar `Field` (bool, enteros, f32/f64, String, Vec<String>, `Value`
//!   crudo para listas y mapas, `Auto<T>`, `ColorRef` y los enums de `choice!`).
//! - `, since "0.5.0"` al final (antes del `;`) si la opcion llega en otra version (por defecto 0.4.0).
//!
//! Cada archivo de seccion lleva un solo `settings!` (con todas sus tablas): genera los structs y
//! `pub static SETTINGS: &[&[Setting]]`, que `sections/mod.rs` junta en el registro.

use super::Config;

/// Un valor del TOML, sin tipo de Rust (lo que guarda el registro y lo que escribe el archivo).
#[derive(Clone, Debug)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Value>),
    /// Tabla, en el orden del archivo (o el que le dio quien la armo).
    Table(Vec<(String, Value)>),
}

/// Dos tablas son iguales con las mismas claves y valores, en cualquier orden (como en TOML: el
/// archivo que escribe settings puede leerse con otro orden).
impl PartialEq for Value {
    fn eq(&self, o: &Value) -> bool {
        match (self, o) {
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            (Value::Table(a), Value::Table(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v == v2)),
            _ => false,
        }
    }
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Bool(_) => "a boolean",
            Value::Int(_) => "an integer",
            Value::Float(_) => "a number",
            Value::Str(_) => "a string",
            Value::List(_) => "a list",
            Value::Table(_) => "a table",
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Para un campo de una tabla.
    #[allow(dead_code)]
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Table(t) => t.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Las entradas, si es una tabla (si no, ninguna).
    pub fn entries(&self) -> &[(String, Value)] {
        match self {
            Value::Table(t) => t,
            _ => &[],
        }
    }

    /// Pone (o cambia en su lugar) una entrada de una tabla; si no era tabla, pasa a serlo.
    pub fn set_entry(&mut self, key: &str, v: Value) {
        if !matches!(self, Value::Table(_)) {
            *self = Value::Table(Vec::new());
        }
        if let Value::Table(t) = self {
            match t.iter_mut().find(|(k, _)| k == key) {
                Some(e) => e.1 = v,
                None => t.push((key.to_string(), v)),
            }
        }
    }

    pub fn remove_entry(&mut self, key: &str) {
        if let Value::Table(t) = self {
            t.retain(|(k, _)| k != key);
        }
    }

    /// Una linea para mostrar (la interfaz): texto sin comillas, listas separadas por coma.
    pub fn summary(&self) -> String {
        match self {
            Value::Str(s) => s.clone(),
            Value::List(l) => l.iter().map(Value::summary).collect::<Vec<_>>().join(", "),
            Value::Float(f) => {
                let s = format!("{f:.2}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            }
            v => v.to_toml(),
        }
    }

    /// El valor como lo escribe `toml_edit` (las tablas, en linea).
    pub fn to_edit(&self) -> toml_edit::Value {
        match self {
            Value::Bool(b) => (*b).into(),
            Value::Int(i) => (*i).into(),
            Value::Float(f) => (*f).into(),
            Value::Str(s) => s.as_str().into(),
            Value::List(l) => {
                let mut a = toml_edit::Array::new();
                for v in l {
                    a.push(v.to_edit());
                }
                toml_edit::Value::Array(a)
            }
            Value::Table(t) => {
                let mut it = toml_edit::InlineTable::new();
                for (k, v) in t {
                    it.insert(k, v.to_edit());
                }
                toml_edit::Value::InlineTable(it)
            }
        }
    }

    /// Como item de un documento: una lista de tablas va como `[[clave]]` y una tabla como `[clave]`.
    pub fn to_item(&self) -> toml_edit::Item {
        match self {
            Value::List(l) if !l.is_empty() && l.iter().all(|v| matches!(v, Value::Table(_))) => {
                let mut a = toml_edit::ArrayOfTables::new();
                for v in l {
                    if let toml_edit::Item::Table(t) = v.to_item() {
                        a.push(t);
                    }
                }
                toml_edit::Item::ArrayOfTables(a)
            }
            Value::Table(t) => {
                let mut tab = toml_edit::Table::new();
                for (k, v) in t {
                    tab.insert(k, v.to_item());
                }
                // Una tabla que solo tiene tablas (`[profile]` con `[profile.lab]`) no se escribe sola.
                if !t.is_empty() && t.iter().all(|(_, v)| matches!(v, Value::Table(_))) {
                    tab.set_implicit(true);
                }
                toml_edit::Item::Table(tab)
            }
            v => toml_edit::Item::Value(v.to_edit()),
        }
    }

    /// El valor en una linea de TOML (lo que va despues de `clave = `).
    pub fn to_toml(&self) -> String {
        let mut v = self.to_edit();
        v.decor_mut().clear();
        v.to_string()
    }
}

/// Un tipo de Rust que se guarda en el TOML.
pub trait Field: Sized {
    fn to_value(&self) -> Value;
    fn from_value(v: &Value) -> Result<Self, String>;
}

fn wrong(want: &str, v: &Value) -> String {
    format!("expected {want}, found {}", v.type_name())
}

impl Field for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Bool(b) => Ok(*b),
            _ => Err(wrong("true or false", v)),
        }
    }
}

macro_rules! int_field {
    ($($t:ty),*) => {$(
        impl Field for $t {
            fn to_value(&self) -> Value {
                Value::Int(*self as i64)
            }
            fn from_value(v: &Value) -> Result<Self, String> {
                match v {
                    Value::Int(i) => <$t>::try_from(*i).map_err(|_| format!("{i} is out of range ({}..{})", <$t>::MIN, <$t>::MAX)),
                    _ => Err(wrong("an integer", v)),
                }
            }
        }
    )*};
}
int_field!(i64, i32, u32, u16, u8, usize);

impl Field for f64 {
    fn to_value(&self) -> Value {
        Value::Float(*self)
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Float(f) if f.is_finite() => Ok(*f),
            Value::Int(i) => Ok(*i as f64),
            _ => Err(wrong("a number", v)),
        }
    }
}

impl Field for f32 {
    fn to_value(&self) -> Value {
        Value::Float(*self as f64)
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        f64::from_value(v).map(|f| f as f32)
    }
}

impl Field for String {
    fn to_value(&self) -> Value {
        Value::Str(self.clone())
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Str(s) => Ok(s.clone()),
            _ => Err(wrong("a string", v)),
        }
    }
}

impl Field for Vec<String> {
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(|s| Value::Str(s.clone())).collect())
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::List(l) => l.iter().map(String::from_value).collect(),
            _ => Err(wrong("a list of strings", v)),
        }
    }
}

/// Crudo: listas de tablas (`[[highlight.rule]]`) y mapas (`[keys]`, `[profile.*]`) que interpreta
/// quien los usa.
impl Field for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        Ok(v.clone())
    }
}

/// `"auto"` (lo decide el preset, ver presets.rs) o un valor.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Auto<T> {
    #[default]
    Preset,
    Set(T),
}

impl<T: Clone> Auto<T> {
    /// El valor puesto o, si es `auto`, el del preset.
    pub fn or(&self, preset: T) -> T {
        match self {
            Auto::Preset => preset,
            Auto::Set(v) => v.clone(),
        }
    }

    pub fn get(&self) -> Option<&T> {
        match self {
            Auto::Preset => None,
            Auto::Set(v) => Some(v),
        }
    }
}

impl<T: Field> Field for Auto<T> {
    fn to_value(&self) -> Value {
        match self {
            Auto::Preset => Value::Str("auto".into()),
            Auto::Set(v) => v.to_value(),
        }
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Str(s) if s == "auto" => Ok(Auto::Preset),
            v => T::from_value(v).map(Auto::Set).map_err(|e| format!("{e} (or \"auto\")")),
        }
    }
}

/// Un enum que se guarda como texto, con las opciones para la interfaz:
///
/// ```ignore
/// choice! {
///     /// Como se dibuja el texto.
///     pub enum Render { Xterm = "xterm" "Like xterm.js", Native = "native" "Native" }
/// }
/// ```
macro_rules! choice {
    // `| "otro"`: un valor viejo que se sigue leyendo (no se ofrece ni se escribe).
    ($(#[$m:meta])* pub enum $E:ident { $($V:ident = $s:literal $(| $old:literal)* $label:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $E { $($V),+ }

        impl $E {
            /// Valor en el TOML y etiqueta en la interfaz.
            #[allow(dead_code)]
            pub const CHOICES: &'static [(&'static str, &'static str)] = &[$(($s, $label)),+];

            #[allow(dead_code)]
            pub fn as_str(self) -> &'static str {
                match self { $($E::$V => $s),+ }
            }
        }

        impl $crate::config::schema::Field for $E {
            fn to_value(&self) -> $crate::config::schema::Value {
                $crate::config::schema::Value::Str(self.as_str().into())
            }
            fn from_value(v: &$crate::config::schema::Value) -> Result<Self, String> {
                match v.as_str() {
                    $(Some($s $(| $old)*) => Ok($E::$V),)+
                    _ => Err(format!("expected one of {}", [$(concat!("\"", $s, "\"")),+].join(", "))),
                }
            }
        }
    };
}
pub(crate) use choice;

/// Que control dibuja la interfaz para la opcion (y como se valida al escribirla).
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)]
pub enum Kind {
    Bool,
    Int { min: i64, max: i64, step: i64, unit: &'static str },
    Float { min: f64, max: f64, step: f64, unit: &'static str },
    /// Valor en el TOML y etiqueta (`MiEnum::CHOICES`).
    Choice(&'static [(&'static str, &'static str)]),
    /// `#rrggbb` o una referencia al esquema (`fg`, `ansi:3`... ver `ColorRef`).
    Color,
    /// Una familia de fuentes.
    Font,
    /// Lista de familias (respaldo).
    FontList,
    /// Caracteristicas OpenType (`zero`, `ss01`...).
    Features,
    /// Id de un esquema de colores (ver schemes.rs).
    Scheme,
    Text,
    Regex,
    Path,
    /// Una combinacion de teclas (`Ctrl+Alt+T`).
    Combo,
    /// Lista de tablas (`[[highlight.rule]]`): la interfaz muestra un editor de lista con los campos
    /// que encuentra en los elementos (texto, numero o si/no).
    List,
    /// Lista de tablas con sus campos declarados (el editor de lista los muestra con su control y
    /// "+ Add" arma un elemento con los valores por defecto). Ver `ItemField`.
    Items(&'static [ItemField]),
    /// Mapa de claves libres (`[keys]`, `[profile.*]`).
    Map,
}

/// Un campo de los elementos de una lista (`Kind::Items`): `[[highlight.rule]]` con `regex`, `fg`...
///
/// ```ignore
/// rule: Value = Value::List(vec![]), Kind::Items(&[
///     ItemField { key: "regex", label: "Regex", kind: Kind::Regex, default: "''" },
///     ItemField { key: "fg", label: "Color", kind: Kind::Color, default: "\"ansi:11\"" },
/// ]), apply HIGHLIGHT, "Rules", "...";
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemField {
    /// La clave adentro del elemento.
    pub key: &'static str,
    pub label: &'static str,
    /// El control (no `List`, `Items` ni `Map`).
    pub kind: Kind,
    /// El valor de un elemento nuevo, como se escribe en TOML (`"''"`, `"true"`, `"3"`).
    pub default: &'static str,
}

impl ItemField {
    /// `default` ya como valor.
    pub fn default_value(&self) -> Value {
        let text = format!("x = {}", self.default);
        match toml::from_str::<toml::Table>(&text).ok().and_then(|t| t.get("x").cloned()) {
            Some(v) => from_toml(&v),
            None => Value::Str(String::new()),
        }
    }
}

/// Un valor de `toml` (el parser sin posiciones) a `Value`.
pub fn from_toml(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::Str(s.clone()),
        toml::Value::Integer(i) => Value::Int(*i),
        toml::Value::Float(f) => Value::Float(*f),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(d) => Value::Str(d.to_string()),
        toml::Value::Array(a) => Value::List(a.iter().map(from_toml).collect()),
        toml::Value::Table(t) => Value::Table(t.iter().map(|(k, v)| (k.clone(), from_toml(v))).collect()),
    }
}

/// Lo que hay que rehacer cuando cambia una opcion. `App::apply` junta los de todas las que
/// cambiaron y hace cada paso una vez.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Apply(pub u16);

#[allow(dead_code)]
impl Apply {
    pub const NONE: Apply = Apply(0);
    /// La paleta de cada pestaña y los colores de la barra.
    pub const PALETTE: Apply = Apply(1);
    /// Fuente nueva (atlas) y la grilla que entra.
    pub const FONT: Apply = Apply(2);
    /// La grilla que entra en el panel (margenes).
    pub const GRID: Apply = Apply(4);
    /// Solo volver a armar los rectangulos de la interfaz.
    pub const CHROME: Apply = Apply(8);
    /// El resaltado de la salida (se arma en otro hilo).
    pub const HIGHLIGHT: Apply = Apply(16);
    /// El mapa de teclas.
    pub const KEYS: Apply = Apply(32);
    /// Opacidad y fondo de la ventana.
    pub const WINDOW: Apply = Apply(64);
    /// Lo que lee la shell (PSReadLine, prompt): se regenera y se avisa a las pestañas.
    pub const SHELL: Apply = Apply(128);
    /// Vale para las pestañas nuevas; nada ahora.
    pub const NEW_TABS: Apply = Apply(256);
    /// El atajo global.
    pub const HOTKEY: Apply = Apply(512);
    /// Lo que solo se lee al arrancar (tamaño inicial): nada ahora.
    pub const RESTART: Apply = Apply(1024);

    pub fn has(self, o: Apply) -> bool {
        self.0 & o.0 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Apply {
    type Output = Apply;
    fn bitor(self, o: Apply) -> Apply {
        Apply(self.0 | o.0)
    }
}

impl std::ops::BitOrAssign for Apply {
    fn bitor_assign(&mut self, o: Apply) {
        self.0 |= o.0;
    }
}

/// Las secciones de la interfaz de settings (la columna de la izquierda), en orden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum Section {
    Appearance,
    Font,
    Cursor,
    Window,
    Tabs,
    Highlighting,
    LinksHints,
    SelectionPaste,
    Bell,
    Keys,
    Profiles,
    StartupHotkey,
    Cover,
    Prompt,
    PsReadLine,
    Online,
    Advanced,
}

#[allow(dead_code)]
impl Section {
    pub const ALL: [Section; 17] = [
        Section::Appearance,
        Section::Font,
        Section::Cursor,
        Section::Window,
        Section::Tabs,
        Section::Highlighting,
        Section::LinksHints,
        Section::SelectionPaste,
        Section::Bell,
        Section::Keys,
        Section::Profiles,
        Section::StartupHotkey,
        Section::Cover,
        Section::Prompt,
        Section::PsReadLine,
        Section::Online,
        Section::Advanced,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::Font => "Font",
            Section::Cursor => "Cursor",
            Section::Window => "Window",
            Section::Tabs => "Tabs & title bar",
            Section::Highlighting => "Highlighting",
            Section::LinksHints => "Links & hints",
            Section::SelectionPaste => "Selection & paste",
            Section::Bell => "Bell & notifications",
            Section::Keys => "Keys",
            Section::Profiles => "Profiles",
            Section::StartupHotkey => "Startup & hotkey",
            Section::Cover => "Cover",
            Section::Prompt => "Prompt",
            Section::PsReadLine => "PSReadLine",
            Section::Online => "Online",
            Section::Advanced => "Advanced",
        }
    }
}

/// Una opcion del registro.
#[allow(dead_code)]
pub struct Setting {
    /// La ruta en el TOML (`font.size`): tambien su id en la busqueda y en la interfaz.
    pub key: &'static str,
    pub section: Section,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub default: fn() -> Value,
    pub get: fn(&Config) -> Value,
    /// Valida y guarda; el error dice que se esperaba.
    pub set: fn(&mut Config, &Value) -> Result<(), String>,
    pub apply: Apply,
    /// La version de Etherm que la trajo.
    pub since: &'static str,
}

#[allow(dead_code)]
impl Setting {
    /// Acepta `"auto"` (lo decide el preset).
    pub fn has_auto(&self) -> bool {
        (self.default)() == Value::Str("auto".into())
    }

    pub fn is_default(&self, cfg: &Config) -> bool {
        (self.get)(cfg) == (self.default)()
    }
}

/// Declara tablas de opciones; ver el comentario del archivo.
macro_rules! settings {
    ($(
        $(#[$sm:meta])*
        pub struct $S:ident in $cfg:ident $(as $tbl:tt)?, section $sec:ident { $($body:tt)* }
    )*) => {
        $( $crate::config::schema::settings!(@struct [$(#[$sm])*] $S $cfg [$($tbl)?] $sec { $($body)* }); )*

        /// Las opciones de este archivo, por tabla (`sections/mod.rs` las junta en el registro).
        pub static SETTINGS: &[&[$crate::config::schema::Setting]] = &[$($S::SETTINGS),*];
    };
    (@struct [$($sm:tt)*] $S:ident $cfg:ident $tblg:tt $sec:ident {
        $(
            $(#[$fm:meta])*
            $f:ident : $t:ty = $def:expr, $kind:expr, apply $($ap:ident)|+, $label:literal, $help:literal $(, since $since:literal)? ;
        )*
    }) => {
        $($sm)*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $S { $( $(#[$fm])* pub $f: $t, )* }

        impl Default for $S {
            fn default() -> Self {
                Self { $( $f: $def, )* }
            }
        }

        impl $S {
            pub const SETTINGS: &'static [$crate::config::schema::Setting] = &[$(
                $crate::config::schema::Setting {
                    key: $crate::config::schema::settings!(@key $cfg $tblg $f),
                    section: $crate::config::schema::Section::$sec,
                    label: $label,
                    help: $help,
                    kind: { #[allow(unused_imports)] use $crate::config::schema::Kind; $kind },
                    default: || { let v: $t = $def; $crate::config::schema::Field::to_value(&v) },
                    get: |c| $crate::config::schema::Field::to_value(&c.$cfg.$f),
                    set: |c, v| {
                        c.$cfg.$f = $crate::config::schema::Field::from_value(v)?;
                        Ok(())
                    },
                    apply: $crate::config::schema::Apply($($crate::config::schema::Apply::$ap.0)|+),
                    since: $crate::config::schema::settings!(@since $($since)?),
                },
            )*];
        }
    };
    (@key $cfg:ident [] $f:ident) => { concat!(stringify!($cfg), ".", stringify!($f)) };
    (@key $cfg:ident [""] $f:ident) => { stringify!($f) };
    (@key $cfg:ident [$tbl:literal] $f:ident) => { concat!($tbl, ".", stringify!($f)) };
    (@since) => { "0.4.0" };
    (@since $s:literal) => { $s };
}
pub(crate) use settings;
