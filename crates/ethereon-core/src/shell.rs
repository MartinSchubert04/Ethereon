//! Parser de comandos de shell (sintaxis POSIX/bash, lo suficiente para las reglas).
//!
//! Convierte una linea en la lista de comandos simples que se van a ejecutar: separa
//! por `|`, `;`, `&&`, `||`, `&` y saltos de linea, y entra en `$( )`, backticks,
//! `<( )`, `sh -c '...'`, `eval`, `find -exec`, y envoltorios como `sudo`, `xargs`,
//! `timeout` o `env`. Cuando no puede saber que se va a correr (un nombre de programa
//! que sale de una variable, algo que entra a una shell por un pipe) lo marca como
//! `hidden` y las reglas lo tratan con desconfianza.
//!
//! Tambien entiende lo que una linea arma para si misma:
//!
//! - Variables con un valor fijo (`C='--context=x'; oc $C get`): si se asignan una sola
//!   vez (o siempre con el mismo texto), sin condiciones y antes de usarse, `$C` vale ese
//!   texto. Si algo mas la puede cambiar (`read`, `for`, una funcion, `$(( ))`...), no.
//! - Funciones definidas en la misma linea (`chk() { ...; }; chk a`): el cuerpo se revisa
//!   como cualquier comando, y llamarla no corre otro programa.
//! - `case`, `[[ ]]`, `(( ))`, `$(( ))` y `for` en cualquier lugar, como sintaxis.
//!
//! La aritmetica de bash (`$((x))`, `${a[x]}`, `${s:x}`, `[[ $x -eq 1 ]]`) evalua el valor
//! de una variable como expresion, y `a[$(cmd)]` adentro corre `cmd`. Por eso, con un valor
//! que no se sabe si es un numero, la palabra queda con una nota (`note`): corre lo que se
//! ve, pero no cuenta como inspeccion.

use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use crate::{opts, sed};

/// En `numtext`, una parte que recien se sabe al correr y puede ser cualquier cosa.
pub(crate) const VAGUE: char = '\u{1}';

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Word {
    /// Texto sin comillas. Las expansiones quedan como `$VAR` o `$(...)`.
    pub text: String,
    /// Tiene `$VAR`, `${}`, `$( )` o backticks: el valor real se sabe recien al correr.
    pub dynamic: bool,
    /// Tiene `*`, `?`, `[` o llaves sin comillas: la shell lo expande.
    pub glob: bool,
    pub quoted: bool,
    /// Algo adentro de la palabra hace que no se pueda saber que corre (por ejemplo un
    /// comando dentro de `${...}`); el motivo. El comando entero queda como oculto.
    pub hide: Option<String>,
    /// Corre lo que se ve, pero no cuenta como inspeccion (aritmetica con un valor de
    /// afuera, una variable que cambia que corre un programa); el motivo.
    pub note: Option<String>,
    /// El texto con cada parte dinamica que seguro es un numero escrita `0`, y las otras
    /// `VAGUE`: para saber si el valor es un numero.
    pub(crate) numtext: String,
    /// Tiene, sin comillas, el valor de una variable conocida: la shell la parte en palabras.
    pub(crate) split: bool,
    /// Salio de una variable: no es una palabra clave aunque diga `if` o `case`.
    pub(crate) expanded: bool,
    /// Donde hay `{`, `}`, `,` y `.` sin comillas: lo que bash expande (`/etc/{a,b}`).
    pub(crate) bare: Vec<usize>,
}

impl Word {
    /// El valor es un numero entero (o vacio).
    pub(crate) fn is_num(&self) -> bool {
        is_num_text(&self.numtext)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Redir {
    pub op: String,
    pub target: Word,
}

impl Redir {
    /// Escribe en un archivo (no en /dev/null ni en otro descriptor).
    pub fn writes_file(&self) -> bool {
        self.op.contains('>') && self.target.text != "/dev/null"
    }
}

#[derive(Clone, Debug, Default)]
pub struct Simple {
    pub argv: Vec<Word>,
    pub redirs: Vec<Redir>,
    /// Recibe la salida de otro comando por un pipe.
    pub stdin_piped: bool,
    /// Es un envoltorio (`sudo`, `xargs`...): el comando de adentro aparece aparte.
    pub wrapper: bool,
    /// No se puede saber que va a correr; el motivo.
    pub hidden: Option<String>,
    /// Corre lo que se ve, pero no cuenta como inspeccion; el motivo.
    pub note: Option<String>,
    /// Llama a una funcion definida antes en la misma linea (su cuerpo se reviso aparte).
    pub func: bool,
    /// Solo corre si la shell no es bash (`[[ $x =~ a|b ]]`: en dash, `b` es un programa). Las
    /// reglas de lo prohibido lo miran; para Inspect es la prueba que parece.
    pub maybe: bool,
}

impl Simple {
    pub fn program(&self) -> &str {
        self.argv.first().map(|w| basename(&w.text)).unwrap_or("")
    }
    pub fn args(&self) -> &[Word] {
        if self.argv.is_empty() {
            &[]
        } else {
            &self.argv[1..]
        }
    }
}

pub fn basename(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

/// Caracteres que no se ven pero cambian lo que corre: control (menos tab/nl/cr), marcas
/// de direccion (bidi), de ancho cero y espacios que no son ASCII (la shell no los toma como
/// separador: `ls<U+00A0>-la` es un solo programa). Si aparece uno, el comando no es lo que parece.
/// Un `\r` solo vale en un fin de linea de Windows: suelto, bash lo toma como parte de la palabra
/// y una consola serie como un Enter.
pub fn suspicious_char(src: &str) -> Option<String> {
    let mut it = src.chars().peekable();
    while let Some(c) = it.next() {
        let bad = (c.is_control() && !matches!(c, '\t' | '\n') && !(c == '\r' && it.peek() == Some(&'\n')))
            || (c.is_whitespace() && !c.is_ascii())
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}');
        if bad {
            return Some(format!("the command has a hidden character (U+{:04X})", c as u32));
        }
    }
    None
}

pub fn parse(src: &str) -> Result<Vec<Simple>, String> {
    let chars: Vec<char> = src.chars().collect();
    // Cada pasada usa lo que la anterior supo de las variables y funciones; cuando ya no
    // cambia nada, esa es la lectura.
    let mut known = Known::default();
    for _ in 0..4 {
        let mut out = Out::new(known.clone());
        parse_into(&chars, &mut out, 0)?;
        let next = known_from(&out.facts);
        if next == known {
            return Ok(alternatives(&chars, &known)?.unwrap_or(out.cmds));
        }
        known = next;
    }
    // No se estabilizo: sin resolver nada.
    let mut out = Out::new(Known::default());
    parse_into(&chars, &mut out, 0)?;
    Ok(out.cmds)
}

/// Las variables que toman varios textos fijos (`for c in "$A" "$B"`): la linea se lee con
/// cada combinacion y quedan todos los comandos (cada uno corre con alguno de esos valores).
fn alternatives(chars: &[char], known: &Known) -> Result<Option<Vec<Simple>>, String> {
    if known.alts.is_empty() {
        return Ok(None);
    }
    let keys: Vec<(&Key, &Vec<String>)> = known.alts.iter().collect();
    let total = keys.iter().try_fold(1usize, |t, (_, v)| t.checked_mul(v.len()).filter(|t| *t <= 16));
    let Some(total) = total else { return Ok(None) };
    let mut cmds = Vec::new();
    let mut seen = HashSet::new();
    for combo in 0..total {
        let mut k = known.clone();
        let mut i = combo;
        for (key, vals) in &keys {
            k.vals.insert((*key).clone(), vals[i % vals.len()].clone());
            i /= vals.len();
        }
        let mut out = Out::new(k);
        parse_into(chars, &mut out, 0)?;
        for c in out.cmds {
            if seen.insert(format!("{c:?}")) {
                cmds.push(c);
            }
        }
    }
    Ok(Some(cmds))
}

const MAX_DEPTH: usize = 8;

const ARITH_NOTE: &str = "arithmetic on a value that is only known at run time can run commands";

// --------------------------------------------------------------- lo que sabe la linea

/// Una variable o funcion: el alcance (la linea, o el script de un `sh -c`) y el nombre.
type Key = (u64, String);

#[derive(Clone, Debug, PartialEq)]
enum Val {
    /// Un texto fijo.
    Lit(String),
    /// Seguro un numero (resultado de `$(( ))`, `$(date +%s)`...).
    Num,
    /// No se sabe, pero empieza con algo fijo que no es `-` (`/srv/$x`, los nombres de `*.log`
    /// no: uno puede ser `-x.log`; los de `/var/log/*` y `*/` si).
    Fixed,
    Other,
}

/// Lo que empieza asi, escrito en la linea, no puede ser una opcion.
fn fixed_start(t: &str) -> bool {
    t.starts_with("*/") || t.starts_with(|c: char| !matches!(c, '-' | '*' | '?' | '[' | '$' | '`' | '+' | '@' | '!'))
}

/// Lo que una pasada sabe de las variables y funciones de la linea.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    vals: HashMap<Key, String>,
    /// Toma uno de varios textos fijos (`for c in a b`): se lee la linea con cada uno.
    alts: HashMap<Key, Vec<String>>,
    nums: HashSet<Key>,
    /// Su valor no puede ser una opcion (`Val::Fixed`).
    fixed: HashSet<Key>,
    funcs: HashSet<Key>,
    /// Arreglos asociativos (`declare -A`): sus indices son texto, no aritmetica.
    assoc: HashSet<Key>,
}

/// Una asignacion (o definicion de funcion): el valor, si corre siempre que corre su
/// bloque, el orden y el bloque.
struct Def {
    val: Val,
    sure: bool,
    seq: usize,
    block: usize,
}

/// Un uso: el orden y los bloques abiertos en ese punto.
struct Use {
    seq: usize,
    blocks: Vec<usize>,
}

/// Lo que se va viendo en una pasada, para la siguiente.
#[derive(Default)]
struct Facts {
    assigns: HashMap<Key, Vec<Def>>,
    /// Cambian de otra forma (`read`, `unset`, `select`...).
    tainted: HashSet<Key>,
    /// Alcances donde algo puede cambiar cualquier variable (`source`, `declare -n`).
    opaque: HashSet<u64>,
    uses: HashMap<Key, Vec<Use>>,
    defs: HashMap<Key, Vec<Def>>,
    calls: HashMap<Key, Vec<Use>>,
    unset: HashSet<Key>,
    assoc: HashMap<Key, Vec<Def>>,
}

/// Cada uso tiene antes una asignacion que seguro corrio: en su mismo bloque o en uno que
/// lo contiene, sin condiciones adentro de ese bloque.
fn covered(defs: &[Def], uses: &[Use]) -> bool {
    uses.iter().all(|u| defs.iter().any(|d| d.sure && d.seq < u.seq && u.blocks.contains(&d.block)))
}

/// Variables de bash que no guardan lo que se les asigna.
const SPECIAL_VARS: &[&str] = &[
    "RANDOM", "SRANDOM", "SECONDS", "LINENO", "BASHPID", "EPOCHSECONDS", "EPOCHREALTIME", "HISTCMD", "BASH_COMMAND",
    "FUNCNAME", "GROUPS", "DIRSTACK", "PIPESTATUS", "BASH_SUBSHELL", "OPTIND", "OPTARG", "REPLY", "PWD", "OLDPWD",
];

fn known_from(f: &Facts) -> Known {
    let mut k = Known::default();
    for (key, list) in &f.assigns {
        if f.tainted.contains(key) || f.opaque.contains(&key.0) || SPECIAL_VARS.contains(&key.1.as_str()) {
            continue;
        }
        if !covered(list, f.uses.get(key).map_or(&[], |u| &u[..])) {
            continue;
        }
        let lits: Option<Vec<String>> = list.iter().map(|a| if let Val::Lit(v) = &a.val { Some(v.clone()) } else { None }).collect();
        if let Some(mut l) = lits {
            l.sort();
            l.dedup();
            match l.len() {
                1 => {
                    k.vals.insert(key.clone(), l.remove(0));
                }
                2..=6 => {
                    k.alts.insert(key.clone(), l);
                }
                _ => {}
            }
        }
        if list.iter().all(|a| match &a.val {
            Val::Num => true,
            Val::Lit(v) => is_num_text(v),
            Val::Fixed | Val::Other => false,
        }) {
            k.nums.insert(key.clone());
        } else if list.iter().all(|a| match &a.val {
            Val::Fixed => true,
            Val::Lit(v) => fixed_start(v),
            Val::Num | Val::Other => false,
        }) {
            k.fixed.insert(key.clone());
        }
    }
    for (key, list) in &f.defs {
        if f.unset.contains(key) || f.opaque.contains(&key.0) {
            continue;
        }
        if covered(list, f.calls.get(key).map_or(&[], |u| &u[..])) {
            k.funcs.insert(key.clone());
        }
    }
    for (key, list) in &f.assoc {
        if !f.unset.contains(key) && !f.opaque.contains(&key.0) && covered(list, f.uses.get(key).map_or(&[], |u| &u[..])) {
            k.assoc.insert(key.clone());
        }
    }
    k
}

fn is_num_text(t: &str) -> bool {
    let t = t.trim();
    let t = t.strip_prefix('-').unwrap_or(t);
    t.chars().all(|c| c.is_ascii_digit())
}

struct Out {
    /// Lo que le entra por el pipe al comando que se esta revisando, si se sabe.
    feed: Option<String>,
    cmds: Vec<Simple>,
    known: Known,
    facts: Facts,
    seq: usize,
    /// Alcance actual: la linea (0) o el script de una shell.
    scope: u64,
    /// Bloques abiertos: el alcance entero, y cada `if`, rama, bucle, `{ }`, `( )`, `$( )`...
    frames: Vec<usize>,
    next_frame: usize,
    /// Dentro de una lista con `&&`, `||`, `|` o `&`: lo que se asigna puede no correr, o
    /// corre en una subshell.
    chain: bool,
    /// El comando lo corre un envoltorio (`timeout`, `command`, un pod): no llama funciones.
    no_func: bool,
}

impl Out {
    fn new(known: Known) -> Out {
        Out {
            feed: None,
            cmds: Vec::new(),
            known,
            facts: Facts::default(),
            seq: 0,
            scope: 0,
            frames: vec![0],
            next_frame: 0,
            chain: false,
            no_func: false,
        }
    }
    fn push(&mut self, s: Simple) {
        self.cmds.push(s);
    }
    fn len(&self) -> usize {
        self.cmds.len()
    }
    fn tick(&mut self) -> usize {
        self.seq += 1;
        self.seq
    }
    fn key(&self, name: &str) -> Key {
        (self.scope, name.to_string())
    }
    fn block(&self) -> usize {
        *self.frames.last().unwrap_or(&0)
    }
    fn open(&mut self) {
        self.next_frame += 1;
        self.frames.push(self.next_frame);
    }
    fn close(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }
    /// Una asignacion de este punto seguro corre cuando corre su bloque.
    fn defining(&self) -> bool {
        !self.chain
    }
    /// Empieza una lista con `&&`, `||`, `|` o `&`.
    fn branch(&mut self) {
        self.chain = true;
    }
    fn here(&mut self) -> Use {
        Use { seq: self.tick(), blocks: self.frames.clone() }
    }
    fn def(&mut self, val: Val, sure: bool) -> Def {
        Def { val, sure, seq: self.tick(), block: self.block() }
    }
    fn used(&mut self, name: &str) {
        let k = self.key(name);
        let u = self.here();
        self.facts.uses.entry(k).or_default().push(u);
    }
    fn assign(&mut self, name: &str, val: Val, defining: bool) {
        let k = self.key(name);
        let d = self.def(val, defining);
        self.facts.assigns.entry(k).or_default().push(d);
    }
    fn taint(&mut self, name: &str) {
        let k = self.key(name);
        self.facts.tainted.insert(k);
    }
    fn value(&self, name: &str) -> Option<String> {
        self.known.vals.get(&self.key(name)).cloned()
    }
    /// Lo que va en `numtext` por el valor (que no se sabe) de una variable. Sin comillas la
    /// shell lo parte, y la segunda parte puede empezar con cualquier cosa.
    fn vague(&self, name: &str, quoted: bool) -> String {
        if self.num(name) {
            "0".into()
        } else if quoted && self.known.fixed.contains(&self.key(name)) {
            format!("/{VAGUE}")
        } else {
            VAGUE.into()
        }
    }
    fn num(&self, name: &str) -> bool {
        self.known.nums.contains(&self.key(name))
    }
}

/// `$( )`, backticks, `<( )`: corre en una subshell.
fn sub_parse(s: &[char], out: &mut Out, depth: usize) -> Result<(), String> {
    let (len, chain) = (out.frames.len(), std::mem::take(&mut out.chain));
    out.open();
    let r = parse_into(s, out, depth);
    out.frames.truncate(len);
    out.chain = chain;
    r
}

/// El script de otra shell (`sh -c '...'`): sus variables y funciones son aparte.
fn script_parse(text: &str, out: &mut Out, depth: usize) -> Result<(), String> {
    let mut h = DefaultHasher::new();
    out.scope.hash(&mut h);
    text.hash(&mut h);
    let saved = (out.scope, std::mem::take(&mut out.frames), out.chain, out.no_func);
    out.scope = h.finish();
    out.next_frame += 1;
    out.frames = vec![out.next_frame];
    out.chain = false;
    out.no_func = false;
    let chars: Vec<char> = text.chars().collect();
    let r = parse_into(&chars, out, depth);
    (out.scope, out.frames, out.chain, out.no_func) = saved;
    r
}

// ------------------------------------------------------------------------- parser

fn is_op(c: char) -> bool {
    matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>' | '\n')
}

fn op_word(t: &str) -> Word {
    Word { text: t.into(), numtext: t.into(), ..Default::default() }
}

fn parse_into(s: &[char], out: &mut Out, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("command is nested too deeply".into());
    }
    let mut i = 0;
    let mut cur = Simple::default();
    let mut piped = false;
    // `case` abiertos; `true` = lo que sigue es un patron.
    let mut cases: Vec<bool> = Vec::new();
    let n = s.len();
    while i < n {
        let c = s[i];
        if c == ' ' || c == '\t' || line_end_cr(s, i) {
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < n && s[i + 1] == '\n' {
            i += 2;
            continue;
        }
        if cases.last() == Some(&true) && cur.argv.is_empty() {
            if c == '\n' || c == ';' {
                i += 1;
                continue;
            }
            if c == '#' {
                i = line_end(s, i);
                continue;
            }
            if word_at(s, i, "esac") {
                cases.pop();
                i += 4;
                continue;
            }
            i = case_pattern(s, i, out, depth)?;
            *cases.last_mut().unwrap() = false;
            out.open();
            continue;
        }
        match c {
            // `;;`, `;&`, `;;&`: termina una rama del `case`.
            ';' if !cases.is_empty() && i + 1 < n && (s[i + 1] == ';' || s[i + 1] == '&') => {
                finish(&mut cur, &mut piped, false, out, depth)?;
                i += 2;
                if i < n && s[i] == '&' {
                    i += 1;
                }
                *cases.last_mut().unwrap() = true;
                out.close();
                out.chain = false;
            }
            '\n' | ';' => {
                finish(&mut cur, &mut piped, false, out, depth)?;
                out.chain = false;
                i += 1;
            }
            '&' if i + 1 < n && s[i + 1] == '>' => {
                // &> archivo  /  &>> archivo
                let op = if i + 2 < n && s[i + 2] == '>' { "&>>" } else { "&>" };
                i += op.len();
                let (w, ni) = redirect_target(s, i, out, depth)?;
                i = ni;
                cur.redirs.push(Redir { op: op.into(), target: w });
            }
            '&' => {
                out.branch();
                let and = i + 1 < n && s[i + 1] == '&';
                i += if and { 2 } else { 1 };
                finish(&mut cur, &mut piped, false, out, depth)?;
                if !and {
                    // `x &` corre en otra subshell; lo que sigue, como despues de `;`.
                    out.chain = false;
                }
            }
            '|' => {
                out.branch();
                if i + 1 < n && s[i + 1] == '|' {
                    i += 2;
                    finish(&mut cur, &mut piped, false, out, depth)?;
                } else {
                    i += if i + 1 < n && s[i + 1] == '&' { 2 } else { 1 };
                    finish(&mut cur, &mut piped, true, out, depth)?;
                }
            }
            '(' => {
                // `(( ))` (y `for (( ; ; ))`): aritmetica, no una subshell.
                let for_head = cur.argv.split_last().is_some_and(|(l, b)| kw(l) && l.text == "for" && b.iter().all(is_keyword));
                if i + 1 < n && s[i + 1] == '(' && (at_command(&cur) || for_head) {
                    if let Some(end) = arith_end(s, i + 2) {
                        if cur.argv.last().is_some_and(|w| kw(w) && w.text == "for") {
                            cur.argv.pop();
                        }
                        let mut w = op_word("((");
                        arith(&s[i + 2..end], &mut w, out, depth)?;
                        cur.argv.push(w);
                        // En una `sh` que no es bash, `((rm -rf x))` son dos subshells.
                        if !for_head && reads_as_command(&s[i + 2..end]) {
                            sub_parse(&s[i + 2..end], out, depth + 1)?;
                        }
                        i = end + 2;
                        continue;
                    }
                }
                // `nombre()`: define una funcion.
                if let Some(name) = func_name(&cur) {
                    let mut j = i + 1;
                    while j < n && (s[j] == ' ' || s[j] == '\t') {
                        j += 1;
                    }
                    if j < n && s[j] == ')' {
                        define(out, &name);
                        cur = Simple::default();
                        i = j + 1;
                        continue;
                    }
                }
                // `x=(a b)`: un arreglo; su valor no es un texto fijo.
                if i > 0 && s[i - 1] == '=' {
                    if let Some(w) = cur.argv.last().filter(|w| is_assignment(w)) {
                        out.taint(&assignment_name(w));
                    }
                }
                finish(&mut cur, &mut piped, false, out, depth)?;
                out.open();
                i += 1;
            }
            ')' => {
                finish(&mut cur, &mut piped, false, out, depth)?;
                out.close();
                i += 1;
            }
            '{' if is_lone_brace(s, i) => {
                // `function nombre {`
                if cur.argv.iter().any(|w| kw(w) && w.text == "function") {
                    if let Some(name) = func_name(&cur) {
                        define(out, &name);
                        cur = Simple::default();
                    }
                }
                finish(&mut cur, &mut piped, false, out, depth)?;
                out.open();
                i += 1;
            }
            '}' if is_lone_brace(s, i) => {
                finish(&mut cur, &mut piped, false, out, depth)?;
                out.close();
                i += 1;
            }
            '#' => i = line_end(s, i),
            '<' | '>' if i + 1 < n && s[i + 1] == '(' => {
                // Sustitucion de proceso <( ) / >( ): se analiza adentro.
                let end = matching_paren(s, i + 2)?;
                sub_parse(&s[i + 2..end], out, depth + 1)?;
                cur.argv.push(Word { text: "<(...)".into(), numtext: VAGUE.into(), dynamic: true, ..Default::default() });
                i = end + 1;
                // Pegado a otra cosa sigue siendo la misma palabra (`<(x)#y` no es un comentario).
                if i < n && !s[i].is_whitespace() && !is_op(s[i]) {
                    return Err("text right after `<( )` is not supported".into());
                }
            }
            '<' | '>' => {
                let (op, ni) = read_redirect_op(s, i, String::new());
                i = ni;
                if op == "<<" || op == "<<-" {
                    return Err("heredocs are not supported; use a file or printf".into());
                }
                let (w, ni) = redirect_target(s, i, out, depth)?;
                i = ni;
                // >&2, <&0: duplicar un descriptor, no es un archivo.
                let dup = op.ends_with('&') && (w.text == "-" || w.text.chars().all(|c| c.is_ascii_digit()));
                if !dup {
                    cur.redirs.push(Redir { op, target: w });
                }
            }
            d if d.is_ascii_digit() && starts_fd_redirect(s, i) => {
                let mut fd = String::new();
                while s[i].is_ascii_digit() {
                    fd.push(s[i]);
                    i += 1;
                }
                let digits = fd.len();
                let (op, ni) = read_redirect_op(s, i, fd);
                i = ni;
                if op[digits..].starts_with("<<") && !op[digits..].starts_with("<<<") {
                    return Err("heredocs are not supported; use a file or printf".into());
                }
                let (w, ni) = redirect_target(s, i, out, depth)?;
                i = ni;
                let dup = op.ends_with('&') && (w.text == "-" || w.text.chars().all(|c| c.is_ascii_digit()));
                if !dup {
                    cur.redirs.push(Redir { op, target: w });
                }
            }
            _ => {
                // `[[ ... ]]`: adentro `<`, `>`, `&&`, `||` y los parentesis son de la prueba.
                if c == '[' && at_command(&cur) && i + 2 < n && s[i + 1] == '[' && s[i + 2].is_whitespace() {
                    let (words, ni) = read_test(s, i + 2, out, depth)?;
                    cur.argv.extend(words);
                    i = ni;
                    continue;
                }
                let (w, ni) = read_word(s, i, out, depth)?;
                i = ni;
                if !cases.is_empty() && at_command(&cur) && kw(&w) && w.text == "esac" {
                    if cases.pop() == Some(false) {
                        out.close();
                    }
                    continue;
                }
                // Los bloques se abren y cierran al leer la palabra clave, antes de leer lo
                // que sigue (`else echo $x` ya no ve lo asignado en el `then`).
                if at_command(&cur) && kw(&w) {
                    match w.text.as_str() {
                        "if" | "while" | "until" | "for" | "select" => out.open(),
                        "else" | "elif" => {
                            out.close();
                            out.open();
                        }
                        "fi" | "done" => out.close(),
                        _ => {}
                    }
                }
                push_word(&mut cur, w);
                if is_case_header(&cur) {
                    cur = Simple::default();
                    cases.push(true);
                }
            }
        }
    }
    finish(&mut cur, &mut piped, false, out, depth)
}

/// Solo palabras clave hasta aca: lo que sigue esta donde va un comando.
fn at_command(cur: &Simple) -> bool {
    cur.argv.iter().all(is_keyword)
}

/// `nombre` de `nombre()` o `function nombre`: la ultima palabra, con solo palabras clave antes.
fn func_name(cur: &Simple) -> Option<String> {
    let (last, before) = cur.argv.split_last()?;
    let ok = kw(last)
        && !last.dynamic
        && !last.glob
        && !KEYWORDS.contains(&last.text.as_str())
        && last.text.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && last.text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        && before.iter().all(|w| is_keyword(w) || (kw(w) && w.text == "function"));
    ok.then(|| last.text.clone())
}

fn define(out: &mut Out, name: &str) {
    let sure = out.defining();
    let k = out.key(name);
    let d = out.def(Val::Other, sure);
    out.facts.defs.entry(k).or_default().push(d);
}

/// `case PALABRA in`, con solo palabras clave antes.
fn is_case_header(cur: &Simple) -> bool {
    let a = &cur.argv;
    let n = a.len();
    n >= 3 && kw(&a[n - 1]) && a[n - 1].text == "in" && kw(&a[n - 3]) && a[n - 3].text == "case" && a[..n - 3].iter().all(is_keyword)
}

/// `palabra` empieza en `i` y termina ahi (espacio, `;`, `)` o fin).
fn word_at(s: &[char], i: usize, word: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    s.len() >= i + w.len() && s[i..i + w.len()] == w[..] && s.get(i + w.len()).is_none_or(|c| c.is_whitespace() || matches!(c, ';' | ')' | '&' | '|'))
}

/// Un patron de `case` (`a|b*)`): se lee (puede tener `$( )`) y se descarta.
fn case_pattern(s: &[char], mut i: usize, out: &mut Out, depth: usize) -> Result<usize, String> {
    let n = s.len();
    if s[i] == '(' {
        i += 1;
    }
    loop {
        while i < n && (s[i] == ' ' || s[i] == '\t') {
            i += 1;
        }
        if i >= n {
            return Err("unterminated case".into());
        }
        match s[i] {
            ')' => return Ok(i + 1),
            '|' => i += 1,
            c if is_op(c) => return Err("unexpected character in a case pattern".into()),
            _ => {
                let (_, ni) = read_word(s, i, out, depth)?;
                if ni == i {
                    return Err("unexpected character in a case pattern".into());
                }
                i = ni;
            }
        }
    }
}

const ARITH_TEST: &[&str] = &["-eq", "-ne", "-lt", "-le", "-gt", "-ge"];

/// `[[ ... ]]` desde despues de `[[`: las palabras, con `[[` y `]]`.
fn read_test(s: &[char], mut i: usize, out: &mut Out, depth: usize) -> Result<(Vec<Word>, usize), String> {
    let n = s.len();
    let mut words = vec![op_word("[[")];
    // Ya paso un `=~`: un `|` es parte de la expresion regular.
    let mut regex = false;
    loop {
        while i < n && (matches!(s[i], ' ' | '\t' | '\n') || line_end_cr(s, i)) {
            i += 1;
        }
        if i + 1 < n && s[i] == '\\' && s[i + 1] == '\n' {
            i += 2;
            continue;
        }
        if i >= n {
            return Err("unterminated [[".into());
        }
        if s[i] == '#' {
            i = line_end(s, i);
            continue;
        }
        if s[i] == ']' && i + 1 < n && s[i + 1] == ']' && (i + 2 >= n || s[i + 2].is_whitespace() || matches!(s[i + 2], ';' | '&' | '|' | ')')) {
            words.push(op_word("]]"));
            // -eq y compania evaluan sus dos lados como aritmetica; `-v a[i]` tambien.
            let mut risky = false;
            for k in 0..words.len() {
                let t = &words[k];
                if t.quoted {
                    continue;
                }
                if ARITH_TEST.contains(&t.text.as_str()) {
                    risky |= [k.checked_sub(1), Some(k + 1)].into_iter().flatten().any(|o| words.get(o).is_some_and(|w| !w.is_num()));
                }
                if t.text == "-v" && words.get(k + 1).is_some_and(|w| w.text.contains('[')) {
                    risky = true;
                }
            }
            if risky {
                words[0].note = Some(ARITH_NOTE.into());
            }
            test_as_commands(&words, out);
            return Ok((words, i + 2));
        }
        // Bash no acepta estos adentro; dash corre lo que sigue como otro comando.
        let next = s.get(i + 1);
        regex |= words.last().is_some_and(|w| !w.quoted && w.text == "=~");
        if s[i] == ';' || (s[i] == '&' && next != Some(&'&')) || (s[i] == '|' && next != Some(&'|') && !regex) {
            return Err(format!("unexpected `{}` inside [[ ]]", s[i]));
        }
        if matches!(s[i], '&' | '|' | '<' | '>' | '(' | ')') {
            let st = i;
            if matches!(s[i], '&' | '|') {
                while i < n && s[i] == s[st] {
                    i += 1;
                }
            } else {
                i += 1;
            }
            let t: String = s[st..i].iter().collect();
            words.push(op_word(&t));
            continue;
        }
        let (w, ni) = read_word(s, i, out, depth)?;
        if ni == i {
            i += 1;
            continue;
        }
        words.push(w);
        i = ni;
    }
}

/// En una `sh` que no es bash (`sudo` corre `sh -c`), `[[ a || reboot ]]` son dos comandos: lo
/// que sigue a un `&&` o `||` se revisa tambien asi, si puede ser un programa. Una prueba de
/// verdad (`-f x`, `$a == b`) no lo parece.
fn test_as_commands(words: &[Word], out: &mut Out) {
    let inner = &words[1..words.len() - 1];
    for seg in inner.split(|w| !w.quoted && matches!(w.text.as_str(), "&&" | "||")).skip(1) {
        let seg: Vec<Word> = seg.iter().skip_while(|w| !w.quoted && matches!(w.text.as_str(), "!" | "(")).take_while(|w| w.quoted || w.text != ")").cloned().collect();
        let Some(first) = seg.first() else { continue };
        let named = !first.dynamic && first.text.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '.' | '~'));
        if named || (first.dynamic && seg.len() == 1 && first.text.starts_with('$')) {
            let hidden = first.dynamic.then(|| format!("in a plain sh, `{}` here is a program that is only known at run time", first.text));
            out.push(Simple { argv: seg, hidden, ..Default::default() });
        }
    }
    for seg in inner.split(|w| !w.quoted && w.text == "|").skip(1) {
        out.push(Simple { argv: seg.to_vec(), maybe: true, ..Default::default() });
    }
}

/// Si lo de adentro de `(( ))` tambien se puede leer como un comando (`reboot`, `rm -rf /x`), y
/// no solo como una cuenta (`i++`, `n > 1`).
fn reads_as_command(body: &[char]) -> bool {
    let t: String = body.iter().collect();
    let t = t.trim();
    if !t.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '.' | '~')) {
        return false;
    }
    let rest = t.split_once(char::is_whitespace).map_or("", |(_, r)| r.trim_start());
    let mut ch = rest.chars();
    match ch.next() {
        None => t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '.' | '-' | '~')),
        Some('-') => ch.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '-'),
        Some(c) => c.is_ascii_alphanumeric() || matches!(c, '/' | '~' | '"' | '\'' | '$' | ';'),
    }
}

/// Agrega una palabra al comando; si trae el valor de una variable sin comillas, la parte
/// como lo hace la shell.
fn push_word(cur: &mut Simple, mut w: Word) {
    let bare = std::mem::take(&mut w.bare);
    // `X={a,b}` no se expande (salvo en `export X={a,b}`, que es un argumento).
    let assigns = is_assignment(&w) && cur.argv.iter().all(|a| is_keyword(a) || is_assignment(a));
    if !assigns {
        match braces(&w, &bare) {
            Some(Ok(words)) if !w.split => return cur.argv.extend(words),
            Some(_) => w.hide = Some("this `{...}` cannot be expanded here".into()),
            None => {}
        }
    }
    if !w.split {
        cur.argv.push(w);
        return;
    }
    w.split = false;
    let decl = cur.argv.iter().find(|a| !is_keyword(a)).is_some_and(|a| DECL.contains(&a.text.as_str()));
    let assign_pos = decl || cur.argv.iter().all(|a| is_keyword(a) || is_assignment(a));
    // `X=$Y` no se parte; un texto con comillas y una variable partida no se sabe armar.
    if assign_pos && is_assignment(&w) {
        cur.argv.push(w);
        return;
    }
    if w.quoted {
        w.dynamic = true;
        w.numtext = VAGUE.into();
        cur.argv.push(w);
        return;
    }
    let mut first = true;
    for piece in w.text.split([' ', '\t', '\n']).filter(|p| !p.is_empty()) {
        let mut p = Word {
            text: piece.into(),
            numtext: if w.dynamic { VAGUE.into() } else { piece.into() },
            dynamic: w.dynamic,
            glob: w.glob,
            expanded: true,
            ..Default::default()
        };
        if first {
            p.hide = w.hide.clone();
            p.note = w.note.clone();
            first = false;
        }
        cur.argv.push(p);
    }
    if first && (w.hide.is_some() || w.note.is_some()) {
        cur.argv.push(w);
    }
}

/// Un numero que no se sabe cual es, dentro de una expansion de llaves (`{1..5000}`).
const SOME_NUMBER: char = '\0';

/// Las palabras que arma bash con las llaves sin comillas de `w` (`/etc/{a,b}`, `{a..f}`), o
/// None si no hay que expandir. `Err` si son demasiadas.
fn braces(w: &Word, bare: &[usize]) -> Option<Result<Vec<Word>, ()>> {
    let t: Vec<(char, bool)> = w.text.char_indices().map(|(i, c)| (c, bare.binary_search(&i).is_ok())).collect();
    match t.iter().filter(|c| **c == ('{', true)).count() {
        0 => return None,
        1..=200 => {}
        _ => return Some(Err(())),
    }
    let all = match brace_list(&t, 0) {
        Ok(all) if all.len() == 1 && all[0].len() == t.len() => return None,
        Ok(all) => all,
        Err(()) => return Some(Err(())),
    };
    let word = |t: Vec<(char, bool)>| {
        let some = t.iter().any(|(c, _)| *c == SOME_NUMBER);
        let text: String = t.iter().map(|(c, _)| *c).collect();
        Word {
            numtext: if w.dynamic { VAGUE.into() } else { text.replace(SOME_NUMBER, "0") },
            text: text.replace(SOME_NUMBER, "$n"),
            dynamic: w.dynamic || some,
            ..w.clone()
        }
    };
    Some(Ok(all.into_iter().filter(|t| !t.is_empty() || w.quoted).map(word).collect()))
}

fn brace_list(t: &[(char, bool)], depth: usize) -> Result<Vec<Vec<(char, bool)>>, ()> {
    if depth > 64 {
        return Err(());
    }
    for i in (0..t.len()).filter(|&i| t[i] == ('{', true)) {
        // El cierre, y las comas de este nivel.
        let (mut level, mut cuts, mut end) = (0, vec![i], None);
        for (j, c) in t.iter().enumerate().skip(i) {
            match c {
                ('{', true) => level += 1,
                ('}', true) => level -= 1,
                (',', true) if level == 1 => cuts.push(j),
                _ => {}
            }
            if level == 0 {
                end = Some(j);
                break;
            }
        }
        let Some(end) = end else { continue };
        let mut parts: Vec<Vec<(char, bool)>> = Vec::new();
        if cuts.len() > 1 {
            cuts.push(end);
            for c in cuts.windows(2) {
                parts.extend(brace_list(&t[c[0] + 1..c[1]], depth + 1)?);
            }
        } else {
            match brace_range(&t[i + 1..end]) {
                Some(p) => parts = p.into_iter().map(|p| p.chars().map(|c| (c, false)).collect()).collect(),
                None => continue,
            }
        }
        let tails = brace_list(&t[end + 1..], depth + 1)?;
        if parts.len() * tails.len() > 2000 {
            return Err(());
        }
        return Ok(parts.iter().flat_map(|p| tails.iter().map(move |q| [&t[..i], p, q].concat())).collect());
    }
    Ok(vec![t.to_vec()])
}

/// `a..e`, `1..9`, `1..9..2`. De una lista larga de numeros, los primeros y uno cualquiera.
fn brace_range(t: &[(char, bool)]) -> Option<Vec<String>> {
    let text: String = t.iter().map(|(c, _)| *c).collect();
    let p: Vec<&str> = text.split("..").collect();
    if !(2..=3).contains(&p.len()) || t.iter().any(|(c, bare)| *c == '.' && !bare) {
        return None;
    }
    let step: i64 = p.get(2).map_or(Some(1), |s| s.parse().ok())?;
    if let (Ok(a), Ok(b)) = (p[0].parse::<i64>(), p[1].parse::<i64>()) {
        let count = a.abs_diff(b) / step.unsigned_abs().max(1) + 1;
        let dir = if a <= b { 1 } else { -1 };
        let step = i64::try_from(step.unsigned_abs().max(1)).ok()?;
        let mut out: Vec<String> = (0..count.min(10) as i64).filter_map(|k| a.checked_add(dir * k.checked_mul(step)?)).map(|n| n.to_string()).collect();
        if count > 10 || p[0].starts_with('0') || p[1].starts_with('0') {
            out.push(SOME_NUMBER.to_string());
        }
        return Some(out);
    }
    let one = |s: &str| (s.len() == 1).then(|| s.as_bytes()[0]).filter(|c| c.is_ascii_alphabetic());
    let (a, b) = (one(p[0])?, one(p[1])?);
    let all: Vec<String> = (a.min(b)..=a.max(b)).map(|c| char::from(c).to_string()).collect();
    Some(if a <= b { all } else { all.into_iter().rev().collect() })
}

/// `{` y `}` solo separan cuando van sueltos (grupos `{ cmd; }`), no en `a{b,c}`.
fn is_lone_brace(s: &[char], i: usize) -> bool {
    let before = i == 0 || s[i - 1].is_whitespace() || matches!(s[i - 1], ';' | '&' | '|' | ')');
    let after = i + 1 >= s.len() || s[i + 1].is_whitespace() || matches!(s[i + 1], ';');
    before && after
}

fn starts_fd_redirect(s: &[char], mut i: usize) -> bool {
    // Solo al principio de una palabra: "2>err" si, "a2>b" no llega aca.
    if i > 0 && !s[i - 1].is_whitespace() && !is_op(s[i - 1]) {
        return false;
    }
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    i < s.len() && (s[i] == '<' || s[i] == '>')
}

fn read_redirect_op(s: &[char], mut i: usize, mut op: String) -> (String, usize) {
    let first = s[i];
    op.push(first);
    i += 1;
    while i < s.len() && op.len() < 4 {
        let c = s[i];
        let ok = match first {
            '>' => matches!(c, '>' | '|' | '&') && !op.ends_with('&'),
            _ => matches!(c, '<' | '>' | '&' | '-') && !op.ends_with('&') && !op.ends_with('-'),
        };
        if !ok {
            break;
        }
        op.push(c);
        i += 1;
    }
    (op, i)
}

fn redirect_target(s: &[char], mut i: usize, out: &mut Out, depth: usize) -> Result<(Word, usize), String> {
    while i < s.len() && (s[i] == ' ' || s[i] == '\t') {
        i += 1;
    }
    if i >= s.len() || is_op(s[i]) {
        return Err("redirection without a target".into());
    }
    let (mut w, i) = read_word(s, i, out, depth)?;
    let bare = std::mem::take(&mut w.bare);
    match braces(&w, &bare) {
        None => Ok((w, i)),
        Some(Ok(mut all)) if all.len() == 1 => Ok((all.remove(0), i)),
        Some(_) => Err("a redirection to several files is not supported".into()),
    }
}

/// `\r` de un fin de linea de Windows.
fn line_end_cr(s: &[char], i: usize) -> bool {
    s[i] == '\r' && s.get(i + 1) == Some(&'\n')
}

/// El fin de la linea (donde termina un comentario).
fn line_end(s: &[char], mut i: usize) -> usize {
    while i < s.len() && s[i] != '\n' {
        i += 1;
    }
    i
}

/// Donde sigue el texto despues de lo que empieza en `i`: un caracter, o algo entero (lo
/// escapado, entre comillas, `$( )`, `${ }`, backticks) aunque adentro tenga comillas,
/// parentesis o llaves. Con `quoted` se esta entre comillas dobles: `'` es un caracter mas.
/// Todo lo que busca un cierre pasa por aca, para partir el texto igual que lo hace bash.
fn skip(s: &[char], i: usize, quoted: bool) -> Result<usize, String> {
    // Un `$(` adentro de otro es una llamada adentro de otra: con miles se acabaria la pila.
    thread_local!(static NESTED: Cell<usize> = const { Cell::new(0) });
    let depth = NESTED.get();
    if depth > 100 {
        return Err("command is nested too deeply".into());
    }
    NESTED.set(depth + 1);
    let r = skip_one(s, i, quoted);
    NESTED.set(depth);
    r
}

fn skip_one(s: &[char], i: usize, quoted: bool) -> Result<usize, String> {
    let next = s.get(i + 1).copied();
    match s[i] {
        '\\' => Ok((i + 2).min(s.len())),
        '`' => Ok(read_backtick(s, i + 1, quoted)?.1),
        '\'' if !quoted => single_end(s, i + 1),
        '"' if !quoted => double_end(s, i + 1),
        '<' | '>' if !quoted && next == Some('(') => Ok(matching_paren(s, i + 2)? + 1),
        '$' => match next {
            Some('(') => Ok(matching_paren(s, i + 2)? + 1),
            Some('{') => Ok(matching_brace(s, i + 2, quoted)? + 1),
            Some('\'') if !quoted => ansi_end(s, i + 2),
            // `$$'x'`: el pid y despues unas comillas comunes.
            Some(c) if "$!?#@*-".contains(c) || c.is_ascii_digit() => Ok(i + 2),
            _ => Ok(i + 1),
        },
        _ => Ok(i + 1),
    }
}

/// Despues del `'` que cierra.
fn single_end(s: &[char], i: usize) -> Result<usize, String> {
    s[i.min(s.len())..].iter().position(|&c| c == '\'').map(|p| i + p + 1).ok_or_else(|| "unterminated single quote".into())
}

/// Despues del `'` que cierra un `$'...'`, donde `\'` no cierra.
fn ansi_end(s: &[char], mut i: usize) -> Result<usize, String> {
    while i < s.len() {
        match s[i] {
            '\\' => i += 2,
            '\'' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err("unterminated single quote".into())
}

/// Despues de la `"` que cierra.
fn double_end(s: &[char], mut i: usize) -> Result<usize, String> {
    while i < s.len() {
        if s[i] == '"' {
            return Ok(i + 1);
        }
        i = skip(s, i, true)?;
    }
    Err("unterminated double quote".into())
}

/// Si en `i` va un comando (para saber si `case` es la palabra clave), mirando desde `from`.
fn command_position(s: &[char], from: usize, i: usize) -> bool {
    let before = &s[from..i];
    let Some(e) = before.iter().rposition(|c| !matches!(c, ' ' | '\t')) else { return true };
    if matches!(before[e], ';' | '&' | '|' | '(' | ')' | '\n' | '{' | '`') {
        return true;
    }
    let w: String = before[..=e].iter().rev().take_while(|c| !c.is_whitespace() && !is_op(**c)).collect::<Vec<_>>().into_iter().rev().collect();
    matches!(w.as_str(), "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "in" | "!" | "time")
}

/// Indice del `)` que cierra, empezando adentro del parentesis. El `)` de un patron de `case` y
/// el que esta en un comentario no cierran.
fn matching_paren(s: &[char], from: usize) -> Result<usize, String> {
    let mut depth = 1;
    // A que profundidad se abrio cada `case`.
    let mut cases: Vec<i32> = Vec::new();
    let mut start = true;
    let mut i = from;
    while i < s.len() {
        let c = s[i];
        if start && c == '#' {
            i = line_end(s, i);
            continue;
        }
        if start && matches!(c, 'c' | 'e') && command_position(s, from, i) {
            if c == 'c' && word_at(s, i, "case") && s.get(i + 4).is_some_and(|c| c.is_whitespace()) {
                cases.push(depth);
                i += 4;
                continue;
            }
            if c == 'e' && word_at(s, i, "esac") && cases.last() == Some(&depth) {
                cases.pop();
                i += 4;
                start = false;
                continue;
            }
        }
        match c {
            '(' => depth += 1,
            ')' if cases.last() == Some(&depth) => {}
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(i);
                }
            }
            _ => {
                let ni = skip(s, i, false)?;
                start = ni == i + 1 && (c.is_whitespace() || is_op(c));
                i = ni;
                continue;
            }
        }
        start = true;
        i += 1;
    }
    Err("unbalanced parenthesis".into())
}

/// `((` con su `))`: `start` es lo primero adentro; devuelve el indice del primer `)`.
fn arith_end(s: &[char], start: usize) -> Option<usize> {
    matching_paren(s, start).ok().filter(|&e| e + 1 < s.len() && s[e + 1] == ')')
}

/// Indice de la `}` que cierra un `${` cuyo contenido empieza en `i`. Entre comillas dobles, un
/// `'` adentro de las llaves lo leen distinto bash, sh y zsh: si importa donde cierra, no se analiza.
fn matching_brace(s: &[char], mut i: usize, quoted: bool) -> Result<usize, String> {
    while i < s.len() {
        match s[i] {
            '}' => return Ok(i),
            '"' => i = double_end(s, i + 1)?,
            '\'' if quoted => {
                let end = single_end(s, i + 1)?;
                if s[i + 1..end - 1].iter().any(|c| matches!(c, '}' | '"' | '`' | '\\' | '$' | '(')) {
                    return Err("a single quote inside \"${...}\" is read differently by each shell".into());
                }
                i = end;
            }
            _ => i = skip(s, i, quoted)?,
        }
    }
    Err("unterminated ${".into())
}

/// Busca comandos (`$( )`, backticks, `${}` anidados, `<( )`) dentro del cuerpo de un `${...}`,
/// de un patron o de una expresion aritmetica. `quoted`: se esta entre comillas dobles (o en
/// una cuenta), donde `'` no protege nada.
fn scan_expansion(body: &[char], out: &mut Out, depth: usize, quoted: bool) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("command is nested too deeply".into());
    }
    let mut k = 0;
    let mut scratch = Word::default();
    let mut inner_dq = false;
    while k < body.len() {
        let q = quoted || inner_dq;
        match body[k] {
            '\\' => k += 2,
            '"' => {
                inner_dq = !inner_dq;
                k += 1;
            }
            '\'' if !q => k = single_end(body, k + 1)?,
            '$' => k = read_dollar(body, k, &mut scratch, out, depth, q)?,
            '`' => {
                let (inner, ni) = read_backtick(body, k + 1, q)?;
                let chars: Vec<char> = inner.chars().collect();
                sub_parse(&chars, out, depth + 1)?;
                k = ni;
            }
            '<' | '>' if !q && body.get(k + 1) == Some(&'(') => {
                let end = matching_paren(body, k + 2)?;
                sub_parse(&body[k + 2..end], out, depth + 1)?;
                k = end + 1;
            }
            _ => k += 1,
        }
    }
    Ok(())
}

/// El comando de unos backticks y donde sigue el texto. Adentro, `\` solo escapa `` ` ``, `\`
/// y `$` (y `"` si estan entre comillas dobles); delante de otra cosa queda para el comando.
fn read_backtick(s: &[char], mut i: usize, quoted: bool) -> Result<(String, usize), String> {
    let mut inner = String::new();
    while i < s.len() {
        match s[i] {
            '\\' if i + 1 < s.len() => {
                if !(matches!(s[i + 1], '`' | '\\' | '$') || (quoted && s[i + 1] == '"')) {
                    inner.push('\\');
                }
                inner.push(s[i + 1]);
                i += 2;
            }
            '`' => return Ok((inner, i + 1)),
            c => {
                inner.push(c);
                i += 1;
            }
        }
    }
    Err("unterminated backtick".into())
}

/// El texto de un `$'...'` ya decodificado (`\x72m` es `rm`).
fn ansi_text(s: &[char]) -> String {
    let mut out = String::new();
    let mut i = 0;
    let number = |from: usize, radix: u32, max: usize| {
        let n = s[from.min(s.len())..].iter().take(max).take_while(|c| c.is_digit(radix)).count();
        let t: String = s[from.min(s.len())..][..n].iter().collect();
        (u32::from_str_radix(&t, radix).ok().and_then(char::from_u32), n)
    };
    while i < s.len() {
        if s[i] != '\\' || i + 1 >= s.len() {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let c = s[i + 1];
        i += 2;
        let (value, used) = match c {
            'x' => number(i, 16, 2),
            'u' => number(i, 16, 4),
            'U' => number(i, 16, 8),
            '0'..='7' => {
                let (v, n) = number(i - 1, 8, 3);
                (v, n - 1)
            }
            'c' => (s.get(i).map(|c| char::from((*c as u32 & 0x1f) as u8)), 1),
            'n' => (Some('\n'), 0),
            't' => (Some('\t'), 0),
            'r' => (Some('\r'), 0),
            'a' | 'b' | 'e' | 'E' | 'f' | 'v' => (Some('\u{1b}'), 0),
            _ => (Some(c), 0),
        };
        out.extend(value);
        i += used;
    }
    out
}

/// El valor conocido de una variable, en lugar de `$NOMBRE`.
fn subst(w: &mut Word, v: &str, quoted: bool) {
    w.text.push_str(v);
    w.numtext.push_str(v);
    w.expanded = true;
    if !quoted {
        if v.is_empty() || v.chars().any(|c| matches!(c, ' ' | '\t' | '\n')) {
            w.split = true;
        }
        if v.chars().any(|c| matches!(c, '*' | '?' | '[')) {
            w.glob = true;
        }
    }
}

/// Lo que escribe un `$(echo TEXTO)`: es ese texto (`rm $(echo -rf) x` es `rm -rf x`). `before`
/// es cuantos comandos habia antes de leer lo de adentro.
fn printed(inner: &str, out: &Out, before: usize) -> Option<String> {
    let first = inner.trim_start();
    if out.len() != before + 1 || !(first.starts_with("echo") || first.starts_with("printf")) {
        return None;
    }
    output_of(&out.cmds[before])
}

/// La salida de un `echo` o `printf` con todo fijo, sin el salto de linea del final.
fn output_of(c: &Simple) -> Option<String> {
    let args = c.args();
    let plain = args.iter().all(|a| !a.dynamic && !a.glob && !a.text.contains('\\'));
    if !plain || c.func || c.maybe || !c.redirs.is_empty() || c.hidden.is_some() || c.note.is_some() {
        return None;
    }
    let texts: Vec<&str> = args.iter().map(|a| a.text.as_str()).collect();
    match (c.program(), texts.first()) {
        ("echo", Some(a)) if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| "neE".contains(c)) => None,
        ("echo", _) => Some(texts.join(" ").trim_end_matches('\n').to_string()),
        ("printf", Some(&"%s")) if texts.len() == 2 => Some(texts[1].trim_end_matches('\n').to_string()),
        ("printf", Some(a)) if texts.len() == 1 && !a.contains('%') && !a.starts_with('-') => Some(a.trim_end_matches('\n').to_string()),
        _ => None,
    }
}

/// `$...` a partir de `i` (que apunta al `$`). Devuelve el indice siguiente.
fn read_dollar(s: &[char], i: usize, w: &mut Word, out: &mut Out, depth: usize, quoted: bool) -> Result<usize, String> {
    let n = s.len();
    if i + 1 >= n {
        w.text.push('$');
        w.numtext.push('$');
        return Ok(i + 1);
    }
    match s[i + 1] {
        '(' => {
            // $(( )): aritmetica; el resultado es un numero.
            if i + 2 < n && s[i + 2] == '(' {
                if let Some(end) = arith_end(s, i + 3) {
                    arith(&s[i + 3..end], w, out, depth)?;
                    w.text.push_str("$((...))");
                    w.numtext.push('0');
                    w.dynamic = true;
                    return Ok(end + 2);
                }
            }
            let end = matching_paren(s, i + 2)?;
            let before = out.len();
            sub_parse(&s[i + 2..end], out, depth + 1)?;
            let inner: String = s[i + 2..end].iter().collect();
            if let Some(v) = printed(&inner, out, before) {
                subst(w, &v, quoted);
                return Ok(end + 1);
            }
            w.text.push_str("$(...)");
            w.numtext.push(if num_cmd(&inner) { '0' } else { VAGUE });
            w.dynamic = true;
            Ok(end + 1)
        }
        '[' => {
            // $[ ]: la aritmetica vieja. Una sh que no es bash no la conoce y lee lo de adentro
            // como texto comun: con comillas o separadores no se sabe donde termina.
            let mut j = i + 2;
            let mut d = 1;
            while j < n {
                match s[j] {
                    '[' => d += 1,
                    ']' => {
                        d -= 1;
                        if d == 0 {
                            break;
                        }
                    }
                    '\'' | '"' | '`' | '\\' | ';' | '&' | '|' | '\n' => return Err("use $(( )) instead of $[ ]".into()),
                    _ => {}
                }
                j += 1;
            }
            if j >= n {
                return Err("unterminated $[".into());
            }
            arith(&s[i + 2..j], w, out, depth)?;
            w.text.push_str("$[...]");
            w.numtext.push('0');
            w.dynamic = true;
            Ok(j + 1)
        }
        '{' => {
            // La llave que cierra de verdad: puede haber `${` anidados, comillas, `$( )` y
            // backticks adentro (`${x:-${y:-$(cmd)}}`).
            let j = matching_brace(s, i + 2, quoted)?;
            let body = &s[i + 2..j];
            // Los comandos de adentro corren: se analizan como cualquier otro, y ademas el
            // comando entero queda marcado como oculto.
            let before = out.len();
            scan_expansion(body, out, depth + 1, quoted)?;
            if out.len() > before {
                w.hide = Some("a command inside `${...}` runs at run time".into());
            }
            // `${x@P}` expande el valor como un prompt, y eso puede ejecutar comandos.
            if body.ends_with(&['@', 'P']) {
                w.hide = Some("`${...@P}` can run commands stored in a variable".into());
            }
            let text: String = body.iter().collect();
            let start = usize::from(matches!(body.first(), Some('#') | Some('!')));
            let name_end = body[start..].iter().position(|c| !(c.is_ascii_alphanumeric() || *c == '_')).map_or(body.len(), |p| p + start);
            let name: String = body[start..name_end].iter().collect();
            let is_name = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
            if is_name {
                out.used(&name);
            }
            // ${NOMBRE}: una variable conocida vale su texto.
            if start == 0 && is_name && name_end == body.len() {
                if let Some(v) = out.value(&name) {
                    subst(w, &v, quoted);
                    return Ok(j + 1);
                }
            }
            // ${x:=v}, ${x=v}: tambien asigna.
            let rest = &body[name_end..];
            if start == 0 && is_name && (rest.starts_with(&[':', '=']) || rest.first() == Some(&'=')) {
                out.taint(&name);
            }
            if !brace_arith_ok(body, out) {
                w.note = Some(ARITH_NOTE.into());
            }
            let whole = name_end == body.len();
            w.text.push('$');
            w.text.push_str(&text);
            w.numtext.push_str(&match body.first() {
                Some('#') if whole => "0".into(),
                _ if start == 0 && is_name && whole => out.vague(&name, quoted),
                _ => VAGUE.to_string(),
            });
            w.dynamic = true;
            Ok(j + 1)
        }
        c if c.is_ascii_alphabetic() || c == '_' => {
            let mut j = i + 1;
            while j < n && (s[j].is_ascii_alphanumeric() || s[j] == '_') {
                j += 1;
            }
            let name: String = s[i + 1..j].iter().collect();
            out.used(&name);
            if let Some(v) = out.value(&name) {
                subst(w, &v, quoted);
                return Ok(j);
            }
            w.text.push('$');
            w.text.push_str(&name);
            w.numtext.push_str(&out.vague(&name, quoted));
            w.dynamic = true;
            Ok(j)
        }
        c if c.is_ascii_digit() || "@*#?$!-".contains(c) => {
            w.text.push('$');
            w.text.push(c);
            w.numtext.push(if "#?$!".contains(c) { '0' } else { VAGUE });
            w.dynamic = true;
            Ok(i + 2)
        }
        '\'' if !quoted => {
            // $'...' (ANSI-C): puede esconder cualquier caracter con \x..; las reglas ven el texto
            // ya decodificado, pero sigue sin contar como fijo (sh no lo entiende igual).
            let end = ansi_end(s, i + 2)?;
            w.text.push_str(&ansi_text(&s[i + 2..end - 1]));
            w.numtext.push(VAGUE);
            w.dynamic = true;
            w.quoted = true;
            Ok(end)
        }
        '"' if !quoted => {
            // $"...": una traduccion; sin una, el mismo texto.
            w.dynamic = true;
            Ok(i + 1)
        }
        _ => {
            w.text.push('$');
            w.numtext.push('$');
            Ok(i + 1)
        }
    }
}

/// Una expresion aritmetica: corre los comandos de adentro, y si usa un valor que puede no
/// ser un numero, la palabra queda con la nota.
fn arith(body: &[char], w: &mut Word, out: &mut Out, depth: usize) -> Result<(), String> {
    scan_expansion(body, out, depth + 1, true)?;
    if !arith_safe(body, out) {
        w.note.get_or_insert(ARITH_NOTE.into());
    }
    Ok(())
}

/// Una expresion aritmetica no puede correr nada: cada variable que lee es un numero
/// seguro, no hay indices de arreglos ni comandos que puedan devolver otra cosa.
fn arith_safe(b: &[char], out: &mut Out) -> bool {
    let n = b.len();
    let mut ok = true;
    let mut k = 0;
    while k < n {
        let c = b[k];
        if c.is_ascii_digit() {
            // 42, 0x1f, 16#ff
            while k < n && (b[k].is_ascii_alphanumeric() || matches!(b[k], '#' | '@' | '_')) {
                k += 1;
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let st = k;
            while k < n && (b[k].is_ascii_alphanumeric() || b[k] == '_') {
                k += 1;
            }
            let name: String = b[st..k].iter().collect();
            let mut j = k;
            while j < n && b[j] == ' ' {
                j += 1;
            }
            if j < n && b[j] == '[' {
                ok = false;
                continue;
            }
            let mut m = j;
            while m < n && "+-*/%&|^<>=!".contains(b[m]) {
                m += 1;
            }
            let op: String = b[j..m].iter().collect();
            let mut p = st;
            while p > 0 && b[p - 1] == ' ' {
                p -= 1;
            }
            let pre = p >= 2 && ((b[p - 1] == '+' && b[p - 2] == '+') || (b[p - 1] == '-' && b[p - 2] == '-'));
            let sets = pre
                || op == "="
                || op.starts_with("++")
                || op.starts_with("--")
                || (op.len() >= 2 && op.ends_with('=') && !matches!(op.as_str(), "==" | "!=" | "<=" | ">="));
            if sets {
                out.assign(&name, Val::Num, false);
            }
            if op != "=" {
                out.used(&name);
                if !out.num(&name) {
                    ok = false;
                }
            }
            continue;
        }
        match c {
            '$' if k + 1 < n => {
                let d = b[k + 1];
                if d == '(' {
                    if k + 2 < n && b[k + 2] == '(' {
                        if let Some(e) = arith_end(b, k + 3) {
                            ok &= arith_safe(&b[k + 3..e], out);
                            k = e + 2;
                            continue;
                        }
                    }
                    let Ok(e) = matching_paren(b, k + 2) else { return false };
                    let t: String = b[k + 2..e].iter().collect();
                    ok &= num_cmd(&t);
                    k = e + 1;
                } else if d == '{' {
                    let Ok(e) = matching_brace(b, k + 2, true) else { return false };
                    ok &= brace_num(&b[k + 2..e], out);
                    k = e + 1;
                } else if d.is_ascii_alphabetic() || d == '_' {
                    let st = k + 1;
                    let mut e = st;
                    while e < n && (b[e].is_ascii_alphanumeric() || b[e] == '_') {
                        e += 1;
                    }
                    let name: String = b[st..e].iter().collect();
                    out.used(&name);
                    if !out.num(&name) {
                        ok = false;
                    }
                    k = e;
                } else {
                    // $#, $?, $$, $! son numeros; $1, $@... no se sabe.
                    if !"#?$!".contains(d) {
                        ok = false;
                    }
                    k += 2;
                }
            }
            '`' | '\'' | '[' | ']' => {
                ok = false;
                k += 1;
            }
            _ => k += 1,
        }
    }
    ok
}

/// `${...}` dentro de una expresion aritmetica: un largo (`${#x}`) o una variable que es un
/// numero, con un valor por defecto numerico si lo tiene.
fn brace_num(body: &[char], out: &mut Out) -> bool {
    let t: String = body.iter().collect();
    if let Some(r) = t.strip_prefix('#') {
        return r.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    let end = t.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(t.len());
    let (name, rest) = t.split_at(end);
    if !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
        return false;
    }
    out.used(name);
    out.num(name) && (rest.is_empty() || rest.strip_prefix(":-").or(rest.strip_prefix('-')).is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())))
}

/// Los indices (`${a[i]}`) y el desplazamiento y largo (`${s:o:l}`) de un `${...}` son
/// aritmetica.
fn brace_arith_ok(body: &[char], out: &mut Out) -> bool {
    let mut k = usize::from(matches!(body.first(), Some('#') | Some('!')));
    while k < body.len() && (body[k].is_ascii_alphanumeric() || body[k] == '_') {
        k += 1;
    }
    let name: String = body[usize::from(matches!(body.first(), Some('#') | Some('!')))..k].iter().collect();
    let assoc = out.known.assoc.contains(&out.key(&name));
    let mut ok = true;
    if k < body.len() && body[k] == '[' {
        let st = k + 1;
        let mut d = 0;
        let mut e = k;
        while e < body.len() {
            match body[e] {
                '[' => d += 1,
                ']' => {
                    d -= 1;
                    if d == 0 {
                        break;
                    }
                }
                _ => {}
            }
            e += 1;
        }
        let e = e.min(body.len());
        let sub: String = body[st..e].iter().collect();
        if sub != "@" && sub != "*" && !assoc {
            ok &= arith_safe(&body[st..e], out);
        }
        k = e + 1;
    }
    if k < body.len() && body[k] == ':' && !body.get(k + 1).is_some_and(|c| "-=?+".contains(*c)) {
        for part in body[k + 1..].split(|c| *c == ':') {
            ok &= arith_safe(part, out);
        }
    }
    ok
}

/// Un comando cuya salida seguro es un numero: `date +%s`, `date -u +%Y%m%d`.
fn num_cmd(t: &str) -> bool {
    let mut it = t.split_whitespace();
    if it.next() != Some("date") {
        return false;
    }
    let mut fmt = false;
    for a in it {
        if matches!(a, "-u" | "--utc" | "--universal") {
            continue;
        }
        let a = a.trim_matches(|c| c == '\'' || c == '"');
        let Some(f) = a.strip_prefix('+') else { return false };
        let mut ch = f.chars();
        while let Some(c) = ch.next() {
            match c {
                '%' => {
                    if !ch.next().is_some_and(|d| "sNYmdHMSjyuwCGgVUWz".contains(d)) {
                        return false;
                    }
                }
                d if d.is_ascii_digit() => {}
                _ => return false,
            }
        }
        fmt = true;
    }
    fmt
}

fn read_word(s: &[char], mut i: usize, out: &mut Out, depth: usize) -> Result<(Word, usize), String> {
    let mut w = Word::default();
    let n = s.len();
    while i < n {
        let c = s[i];
        // Los mismos separadores que el bucle de `parse_into` (los de bash); si no, un espacio
        // Unicode daria una palabra vacia sin avanzar y el parser no terminaria nunca.
        if matches!(c, ' ' | '\t' | '\n') || line_end_cr(s, i) || is_op(c) {
            break;
        }
        match c {
            // extglob: `?(a|b)`, `*(x)`, `a!(b)`: un patron, no una subshell.
            '?' | '*' | '+' | '@' | '!' if i + 1 < n && s[i + 1] == '(' && (c != '!' || !w.text.is_empty()) => {
                let end = matching_paren(s, i + 2)?;
                let pat: String = s[i..=end].iter().collect();
                scan_expansion(&s[i + 2..end], out, depth + 1, false)?;
                if pat.contains(['$', '`']) {
                    w.dynamic = true;
                }
                w.text.push_str(&pat);
                w.numtext.push(VAGUE);
                w.glob = true;
                i = end + 1;
            }
            '\\' => {
                if i + 1 < n {
                    if s[i + 1] != '\n' {
                        w.text.push(s[i + 1]);
                        w.numtext.push(s[i + 1]);
                        w.quoted = true;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '\'' => {
                w.quoted = true;
                let start = i + 1;
                let mut j = start;
                while j < n && s[j] != '\'' {
                    j += 1;
                }
                if j >= n {
                    return Err("unterminated single quote".into());
                }
                w.text.extend(&s[start..j]);
                w.numtext.extend(&s[start..j]);
                i = j + 1;
            }
            '"' => {
                w.quoted = true;
                i += 1;
                loop {
                    if i >= n {
                        return Err("unterminated double quote".into());
                    }
                    match s[i] {
                        '"' => {
                            i += 1;
                            break;
                        }
                        '\\' if i + 1 < n && "$`\"\\\n".contains(s[i + 1]) => {
                            if s[i + 1] != '\n' {
                                w.text.push(s[i + 1]);
                                w.numtext.push(s[i + 1]);
                            }
                            i += 2;
                        }
                        '$' => i = read_dollar(s, i, &mut w, out, depth, true)?,
                        '`' => {
                            let (inner, ni) = read_backtick(s, i + 1, true)?;
                            let chars: Vec<char> = inner.chars().collect();
                            let before = out.len();
                            sub_parse(&chars, out, depth + 1)?;
                            i = ni;
                            if let Some(v) = printed(&inner, out, before) {
                                subst(&mut w, &v, true);
                            } else {
                                w.text.push_str("`...`");
                                w.numtext.push(VAGUE);
                                w.dynamic = true;
                            }
                        }
                        ch => {
                            w.text.push(ch);
                            w.numtext.push(ch);
                            i += 1;
                        }
                    }
                }
            }
            '$' => i = read_dollar(s, i, &mut w, out, depth, false)?,
            '`' => {
                let (inner, ni) = read_backtick(s, i + 1, false)?;
                let chars: Vec<char> = inner.chars().collect();
                let before = out.len();
                sub_parse(&chars, out, depth + 1)?;
                i = ni;
                if let Some(v) = printed(&inner, out, before) {
                    subst(&mut w, &v, false);
                } else {
                    w.text.push_str("`...`");
                    w.numtext.push(VAGUE);
                    w.dynamic = true;
                }
            }
            '*' | '?' => {
                w.glob = true;
                w.text.push(c);
                w.numtext.push(c);
                i += 1;
            }
            '[' => {
                // Un `[` suelto (`[ -f x ]`) no es un patron: hace falta el `]`.
                if s[i + 1..].iter().take_while(|c| !c.is_whitespace() && !is_op(**c)).any(|c| *c == ']') {
                    w.glob = true;
                }
                w.text.push(c);
                w.numtext.push(c);
                i += 1;
            }
            '{' | '}' | ',' | '.' => {
                w.bare.push(w.text.len());
                w.text.push(c);
                w.numtext.push(c);
                i += 1;
            }
            _ => {
                w.text.push(c);
                w.numtext.push(c);
                i += 1;
            }
        }
    }
    Ok((w, i))
}

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "while", "until", "do", "done", "case", "esac", "!", "{", "}", "function",
    "select", "coproc", "time",
];
/// Las palabras clave que abren algo condicional.
/// Declaran variables: sus argumentos `X=valor` son asignaciones.
const DECL: &[&str] = &["declare", "typeset", "local", "export", "readonly"];
pub const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "ash", "fish", "mksh", "csh", "tcsh"];

/// Se puede leer como palabra clave (no tiene comillas ni salio de una variable).
fn kw(w: &Word) -> bool {
    !w.quoted && !w.expanded
}

fn is_keyword(w: &Word) -> bool {
    kw(w) && KEYWORDS.contains(&w.text.as_str())
}

/// `NOMBRE=`, `NOMBRE+=` o `NOMBRE[i]=`.
fn is_assignment(w: &Word) -> bool {
    match w.text.find('=') {
        Some(p) if p > 0 => {
            let lhs = w.text[..p].strip_suffix('+').unwrap_or(&w.text[..p]);
            let name = match lhs.find('[') {
                Some(b) if lhs.ends_with(']') => &lhs[..b],
                _ => lhs,
            };
            is_name(name)
        }
        _ => false,
    }
}

fn is_name(t: &str) -> bool {
    let mut ch = t.chars();
    ch.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && ch.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn assignment_name(w: &Word) -> String {
    let lhs = &w.text[..w.text.find('=').unwrap_or(0)];
    lhs.split(['[', '+']).next().unwrap_or(lhs).to_string()
}

/// Variables cuyo valor hace que un programa corra otra cosa (un comando, una libreria,
/// el archivo de arranque de bash).
fn risky_var(name: &str) -> bool {
    matches!(
        name,
        "BASH_ENV" | "ENV" | "PS0" | "PS1" | "PS2" | "PS3" | "PS4" | "PROMPT_COMMAND" | "SHELLOPTS" | "BASHOPTS" | "EDITOR"
            | "VISUAL" | "LESSOPEN" | "LESSCLOSE" | "BROWSER" | "SSH_ASKPASS" | "SUDO_ASKPASS" | "GCONV_PATH" | "NODE_OPTIONS"
            | "PERL5OPT" | "PERL5LIB" | "RUBYOPT" | "PYTHONSTARTUP" | "PYTHONPATH" | "PYTHONHOME" | "BASH_XTRACEFD"
            | "PATH" | "CURL_HOME" | "WGETRC" | "XDG_CONFIG_HOME"
    ) || name.starts_with("LD_")
        || name.ends_with("PAGER")
        || name.starts_with("BASH_FUNC_")
        || (name.starts_with("GIT_") && !matches!(name, "GIT_TERMINAL_PROMPT" | "GIT_OPTIONAL_LOCKS"))
}

/// Guarda una asignacion (`w` es `NOMBRE=valor`).
fn record(out: &mut Out, w: &Word, defining: bool) {
    let name = assignment_name(w);
    let eq = w.text.find('=').unwrap_or(0);
    let plain = w.text[..eq] == name;
    let val = if !plain {
        // `x+=`, `a[i]=`: no es el valor entero.
        Val::Other
    } else if !w.dynamic && !w.glob && w.hide.is_none() {
        Val::Lit(w.text[eq + 1..].to_string())
    } else if w.numtext.find('=').is_some_and(|p| is_num_text(&w.numtext[p + 1..])) {
        Val::Num
    } else if w.dynamic && w.hide.is_none() && fixed_start(&w.text[eq + 1..]) {
        Val::Fixed
    } else {
        Val::Other
    };
    out.assign(&name, val, defining && plain);
}

/// El indice de `a[i]=` es aritmetica.
fn index_note(w: &Word, out: &mut Out) -> Option<String> {
    let lhs = &w.text[..w.text.find('=')?];
    let (b, e) = (lhs.find('[')?, lhs.rfind(']')?);
    if out.known.assoc.contains(&out.key(&lhs[..b])) {
        out.used(&lhs[..b]);
        return None;
    }
    let idx = &lhs[b + 1..e];
    (!idx.is_empty() && !idx.chars().all(|c| c.is_ascii_digit())).then(|| ARITH_NOTE.into())
}

fn risk_note(name: &str) -> String {
    format!("setting `{name}` can make a program run something else")
}

fn finish(cur: &mut Simple, piped: &mut bool, next_piped: bool, out: &mut Out, depth: usize) -> Result<(), String> {
    let mut simple = std::mem::take(cur);
    simple.stdin_piped = *piped;
    *piped = next_piped;
    if simple.argv.is_empty() && simple.redirs.is_empty() {
        out.feed = None;
        return Ok(());
    }
    // `echo x | cmd`: lo que le entra a `cmd`.
    if !simple.stdin_piped || simple.redirs.iter().any(|r| r.op.starts_with('<')) {
        out.feed = None;
    }
    let before = out.len();
    expand(simple, out, depth)?;
    out.feed = (next_piped && out.len() == before + 1).then(|| output_of(&out.cmds[before])).flatten();
    Ok(())
}

/// La palabra que un `xargs` arma con lo que lee.
const FROM_STDIN: &str = "$(stdin)";

/// Los argumentos que `xargs` le agrega al comando (o pone en lugar de `{}` con `-I`): los que
/// se saben (`echo -rf x | xargs rm`), o una palabra que recien se sabe al correr.
fn xargs_words(opts: &[Word], inner: &mut Simple, feed: Option<String>) {
    let feed = feed.filter(|f| !f.contains(['\'', '"', '\\', '\n']));
    let mut place: Option<String> = None;
    let mut from_file = false;
    for (i, o) in opts.iter().enumerate() {
        let t = o.text.as_str();
        from_file |= t.starts_with("-a") || t.starts_with("--arg-file");
        if t == "-I" || t == "-J" {
            place = opts.get(i + 1).map(|w| w.text.clone());
        } else if let Some(v) = t.strip_prefix("-I").or_else(|| t.strip_prefix("-i")).or_else(|| t.strip_prefix("--replace")) {
            let v = v.trim_start_matches('=');
            place = Some(if v.is_empty() { "{}".into() } else { v.into() });
        }
    }
    let feed = feed.filter(|_| !from_file);
    let unknown = || Word { text: FROM_STDIN.into(), numtext: VAGUE.into(), dynamic: true, ..Default::default() };
    let Some(place) = place.filter(|p| !p.is_empty()) else {
        match feed {
            Some(f) => inner.argv.extend(f.split_whitespace().map(|p| Word { text: p.into(), numtext: p.into(), quoted: true, ..Default::default() })),
            None => inner.argv.push(unknown()),
        }
        return;
    };
    let shell = SHELLS.contains(&inner.program());
    for w in inner.argv.iter_mut().filter(|w| w.text.contains(&place)) {
        match &feed {
            Some(f) => {
                w.text = w.text.replace(&place, f);
                w.numtext = w.numtext.replace(&place, f);
            }
            // El texto queda adentro de un script: lo que se ve es lo que se revisa, pero lo
            // que entra puede traer otro comando.
            None if shell => w.note = Some("what `xargs` reads ends up inside a shell script".into()),
            None => {
                w.text = w.text.replace(&place, FROM_STDIN);
                w.numtext = VAGUE.into();
                w.dynamic = true;
            }
        }
    }
}

/// `simple` corre `inner` en otro lado (un pod, un contenedor): queda como envoltorio y el
/// comando de adentro se revisa aparte. Lo que entra por un pipe o `<` le llega al de adentro.
fn wrap(mut simple: Simple, inner: Vec<Word>, out: &mut Out, depth: usize) -> Result<(), String> {
    let fed = simple.stdin_piped || simple.redirs.iter().any(|r| r.op.starts_with('<'));
    simple.wrapper = true;
    out.push(simple);
    inner_expand(Simple { argv: inner, stdin_piped: fed, ..Default::default() }, out, depth + 1)
}

/// El comando de un envoltorio: lo corre un programa, no esta shell (no llama funciones).
fn inner_expand(inner: Simple, out: &mut Out, depth: usize) -> Result<(), String> {
    let nf = std::mem::replace(&mut out.no_func, true);
    let r = expand(inner, out, depth);
    out.no_func = nf;
    r
}

/// Lo que un builtin le hace a las variables de la linea.
fn effects(prog: &str, args: &[Word], simple: &mut Simple, out: &mut Out) {
    let names: Vec<String> = args.iter().filter(|a| !a.text.starts_with('-') && is_name(&a.text)).map(|a| a.text.clone()).collect();
    match prog {
        "read" | "mapfile" | "readarray" | "getopts" => names.iter().for_each(|n| out.taint(n)),
        "printf" => {
            if let Some(p) = args.iter().position(|a| a.text == "-v") {
                if let Some(v) = args.get(p + 1) {
                    out.taint(&v.text.split('[').next().unwrap_or("").to_string());
                }
            }
        }
        "let" => {
            for a in args {
                let n: String = a.text.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                out.taint(&n);
            }
        }
        "unset" => {
            for n in &names {
                out.taint(n);
                let k = out.key(n);
                out.facts.unset.insert(k);
            }
        }
        "source" | "." | "trap" | "shopt" | "alias" | "enable" => {
            out.facts.opaque.insert(out.scope);
        }
        _ if DECL.contains(&prog) => {
            if matches!(prog, "declare" | "typeset" | "local") && args.iter().any(|a| a.text.starts_with('-') && a.text.contains('A')) {
                let sure = out.defining() && !simple.stdin_piped;
                for a in args.iter().filter(|a| !a.text.starts_with('-')) {
                    let n = if is_assignment(a) { assignment_name(a) } else { a.text.clone() };
                    if is_name(&n) {
                        let k = out.key(&n);
                        let d = out.def(Val::Other, sure);
                        out.facts.assoc.entry(k).or_default().push(d);
                    }
                }
            }
            // `declare -n` hace que una variable cambie otra.
            if prog != "export" && args.iter().any(|a| a.text.starts_with('-') && a.text.contains('n')) {
                out.facts.opaque.insert(out.scope);
            }
            let defining = out.defining() && !simple.stdin_piped;
            for a in args {
                if is_assignment(a) {
                    record(out, a, defining);
                    let n = assignment_name(a);
                    if risky_var(&n) {
                        simple.note.get_or_insert(risk_note(&n));
                    }
                } else if !a.text.starts_with('-') && is_name(&a.text) && !matches!(prog, "export" | "readonly") {
                    out.taint(&a.text);
                }
            }
        }
        _ => {}
    }
}

/// `for v in palabras`: `v` toma cada palabra, seguro, dentro del bucle (el bloque que abrio
/// el `for`). `select`, o `for v` sin `in` (los argumentos), lo cambian a algo que no se sabe.
fn loop_var(simple: &Simple, out: &mut Out) {
    let a = &simple.argv;
    let Some(v) = a.get(1).filter(|w| kw(w) && is_name(&w.text)).map(|w| w.text.clone()) else { return };
    if a[0].text == "select" || a.get(2).is_none_or(|w| !kw(w) || w.text != "in") {
        out.taint(&v);
        return;
    }
    for w in &a[3..] {
        let val = if !w.dynamic && !w.glob && !w.split && w.hide.is_none() {
            Val::Lit(w.text.clone())
        } else if is_num_text(&w.numtext) && !w.split {
            Val::Num
        } else if w.glob && !w.dynamic && fixed_start(&w.text) {
            Val::Fixed
        } else {
            Val::Other
        };
        out.assign(&v, val, true);
    }
}

/// Saca palabras clave y asignaciones del principio, y abre envoltorios.
fn expand(mut simple: Simple, out: &mut Out, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("command is nested too deeply".into());
    }
    // Una palabra con algo oculto adentro (tambien en asignaciones o redirecciones) vuelve
    // oculto el comando entero.
    let words = || simple.argv.iter().chain(simple.redirs.iter().map(|r| &r.target));
    let hide = words().find_map(|w| w.hide.clone());
    let note = words().find_map(|w| w.note.clone());
    if let Some(h) = hide {
        simple.hidden.get_or_insert(h);
    }
    if let Some(n) = note {
        simple.note.get_or_insert(n);
    }
    let words = simple.argv.iter().take_while(|w| is_keyword(w)).count();
    let timed = simple.argv.drain(..words).next_back().is_some_and(|w| w.text == "time");
    // `time -p cmd` (y `time -f FORMATO cmd`, si `time` es el programa).
    if timed && simple.argv.first().is_some_and(opts::is_opt) {
        simple.argv.insert(0, op_word("time"));
    }
    // `for NOMBRE in palabras` (o `select`): es la estructura del bucle, no un programa (lo
    // que haya en `$( )` dentro de las palabras ya se reviso aparte). Si algo esta oculto, queda.
    if simple.argv.first().is_some_and(|w| kw(w) && (w.text == "for" || w.text == "select")) {
        loop_var(&simple, out);
        if simple.hidden.is_some() || simple.note.is_some() {
            out.push(simple);
        }
        return Ok(());
    }
    // Asignaciones del principio: solas cambian la variable; antes de un programa, solo
    // el entorno de ese programa.
    let n_assign = simple.argv.iter().take_while(|w| is_assignment(w)).count();
    let statement = n_assign == simple.argv.len();
    let defining = statement && out.defining() && !simple.stdin_piped;
    for w in simple.argv[..n_assign].to_vec() {
        let name = assignment_name(&w);
        record(out, &w, defining);
        if risky_var(&name) {
            simple.note.get_or_insert(risk_note(&name));
        }
        if let Some(n) = index_note(&w, out) {
            simple.note.get_or_insert(n);
        }
        if statement && name == "IFS" {
            out.facts.opaque.insert(out.scope);
        }
    }
    simple.argv.drain(..n_assign);
    if simple.argv.is_empty() {
        if !simple.redirs.is_empty() || simple.hidden.is_some() || simple.note.is_some() {
            out.push(simple);
        }
        return Ok(());
    }
    let head = &simple.argv[0];
    if head.dynamic || head.glob {
        simple.hidden = Some(format!("the program name `{}` is only known at run time", head.text));
        out.push(simple);
        return Ok(());
    }
    let prog = simple.program().to_string();
    let args: Vec<Word> = simple.args().to_vec();
    let stdin_piped = simple.stdin_piped;
    {
        let k = out.key(&prog);
        let u = out.here();
        out.facts.calls.entry(k).or_default().push(u);
    }
    // Una funcion definida antes en la misma linea: su cuerpo ya se reviso.
    if !out.no_func && out.known.funcs.contains(&out.key(&prog)) {
        simple.func = true;
        out.push(simple);
        return Ok(());
    }
    effects(&prog, &args, &mut simple, out);

    // `command -v x`: busca, no corre.
    if prog == "command" && args.first().is_some_and(|a| a.text.starts_with('-') && (a.text.contains('v') || a.text.contains('V'))) {
        out.push(simple);
        return Ok(());
    }
    // Envoltorios: el comando de adentro tambien se revisa.
    if let Some(start) = wrapped_at(&prog, &args) {
        let start = match start {
            Ok(i) => i,
            Err(opt) => {
                simple.hidden = Some(format!("`{prog} {opt}`: cannot tell which command runs"));
                out.push(simple);
                return Ok(());
            }
        };
        let mut inner = Simple { argv: args[start..].to_vec(), stdin_piped, ..Default::default() };
        if prog == "env" {
            if args[..start].iter().any(|a| a.text.starts_with("--s") || (a.text.starts_with('-') && !a.text.starts_with("--") && a.text.contains('S'))) {
                simple.hidden = Some("`env -S` builds the command from a string".into());
            }
            for a in args[..start].iter().filter(|a| is_assignment(a)) {
                let n = assignment_name(a);
                if risky_var(&n) {
                    simple.note.get_or_insert(risk_note(&n));
                }
            }
        }
        if prog == "xargs" {
            if inner.argv.is_empty() {
                inner.argv.push(Word { text: "echo".into(), ..Default::default() });
            }
            let feed = out.feed.take();
            xargs_words(&args[..start], &mut inner, feed);
        }
        // `watch` junta las palabras y se las da a una shell (salvo con -x); `flock F -c '...'`, igual.
        let script = match prog.as_str() {
            "watch" if !args[..start].iter().any(|a| a.text == "--exec" || (!a.text.starts_with("--") && a.text.starts_with('-') && a.text.contains('x'))) => Some(&inner.argv[..]),
            "flock" if inner.argv.first().is_some_and(|a| a.text == "-c" || a.text == "--command") => Some(&inner.argv[1..]),
            _ => None,
        };
        // Sin comando adentro, es el programa solo (`env` muestra el entorno).
        simple.wrapper = !inner.argv.is_empty();
        if let Some(words) = script.filter(|w| !w.is_empty()) {
            if words.iter().any(|w| w.dynamic) {
                simple.hidden = Some(format!("`{prog}` gives its command to a shell, and part of it comes from a variable"));
                out.push(simple);
                return Ok(());
            }
            let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            out.push(simple);
            return script_parse(&text, out, depth + 1);
        }
        out.push(simple);
        if !inner.argv.is_empty() {
            inner_expand(inner, out, depth + 1)?;
        }
        return Ok(());
    }

    // `su`/`runuser`/`script` corren un string con `-c`, igual que `sh -c`.
    if matches!(prog.as_str(), "su" | "runuser" | "script") {
        // runuser/su ... -- programa args  (corre ese programa)
        if let Some(pos) = args.iter().position(|a| a.text == "--") {
            let inner = Simple { argv: args[pos + 1..].to_vec(), ..Default::default() };
            simple.wrapper = true;
            out.push(simple);
            if !inner.argv.is_empty() {
                inner_expand(inner, out, depth + 1)?;
            }
            return Ok(());
        }
        let mut it = args.iter();
        let mut script: Option<&Word> = None;
        while let Some(a) = it.next() {
            // `-c cmd`, `-lc cmd`, `-qccmd`, `--command=cmd` (o abreviado, `--com cmd`).
            let short = a.text.strip_prefix('-').filter(|t| !t.starts_with('-'));
            let packed = short.and_then(|t| t.split_once('c')).filter(|(before, _)| before.chars().all(|c| "aeflmpqPhVd".contains(c)));
            let (name, value) = a.text.split_once('=').map_or((a.text.as_str(), None), |(n, v)| (n, Some(v)));
            let long = name.len() > 3 && ("--command".starts_with(name) || "--session-command".starts_with(name));
            if packed.is_some_and(|(_, v)| v.is_empty()) || (long && value.is_none()) {
                script = it.next();
                break;
            }
            if let Some(v) = packed.map(|(_, v)| v).or(value.filter(|_| long)) {
                if a.dynamic {
                    break;
                }
                script_parse(v, out, depth + 1)?;
                out.push(simple);
                return Ok(());
            }
        }
        match script {
            Some(w) if w.dynamic => simple.hidden = Some("the command comes from a variable".into()),
            Some(w) => script_parse(&w.text, out, depth + 1)?,
            None => {}
        }
        out.push(simple);
        return Ok(());
    }

    // Interpretes que corren codigo venido en un argumento: no se puede ver que hacen.
    const INLINE_CODE: &[(&str, &[&str])] = &[
        ("perl", &["-e", "-E"]),
        ("python", &["-c"]),
        ("python2", &["-c"]),
        ("python3", &["-c"]),
        ("ruby", &["-e"]),
        ("node", &["-e", "--eval", "-p", "--print"]),
        ("nodejs", &["-e", "--eval", "-p", "--print"]),
        ("php", &["-r"]),
        ("lua", &["-e"]),
        ("tclsh", &["-"]),
        ("gdb", &["-ex"]),
    ];
    if let Some((_, flags)) = INLINE_CODE.iter().find(|(name, _)| *name == prog) {
        // Tambien juntas (`perl -ne`), hasta la primera letra que lleva un valor pegado.
        let value = match prog.as_str() {
            "perl" => "iImMFxCD",
            "ruby" => "iIFxCTKE",
            "php" => "cdfBRFEStz",
            p if p.starts_with("python") => "WXmQ",
            _ => "",
        };
        let packed = |t: &str, f: &str| {
            f.len() == 2 && t.len() > 1 && t.starts_with('-') && !t.starts_with("--")
                && t[1..].chars().take_while(|c| !value.contains(*c)).any(|c| f.ends_with(c))
        };
        if args.iter().any(|a| flags.iter().any(|f| a.text == *f || packed(&a.text, f) || (f.starts_with("--") && a.text.starts_with(&format!("{f}="))))) {
            simple.hidden = Some(format!("`{prog}` runs code given in an argument"));
        }
        out.push(simple);
        return Ok(());
    }
    // awk/sed: un `system()` o un comando `e` corre una orden de shell.
    if matches!(prog.as_str(), "awk" | "gawk" | "mawk" | "nawk") {
        if args.iter().any(|a| !a.text.starts_with('-') && (a.text.contains("system(") || a.text.contains("|getline") || a.text.contains("| getline") || a.text.contains("print |") || a.text.contains("printf |"))) {
            simple.hidden = Some("this awk program runs a shell command".into());
        }
        out.push(simple);
        return Ok(());
    }
    if prog == "sed" {
        let does = sed::read(&args);
        // Un script que no se puede leer entero y parece tener un `e` tambien queda oculto.
        let maybe = || {
            args.iter().any(|a| {
                let t = a.text.trim_start_matches('-');
                (a.text.starts_with("-e") || a.text.starts_with("--expression") || !a.text.starts_with('-'))
                    && (t.contains(" e ") || t.ends_with('e') && t.len() <= 2 || t.contains("1e") || t.contains(";e") || t.contains("}e"))
            })
        };
        if does.exec || (does.unknown.is_some() && maybe()) {
            simple.hidden = Some("this sed script can run a command (`e`)".into());
        }
        // `w archivo` y `r archivo` son como `> archivo` y `< archivo`.
        for (write, name) in does.files {
            let target = Word { numtext: name.clone(), text: name, quoted: true, ..Default::default() };
            simple.redirs.push(Redir { op: if write { ">" } else { "<" }.into(), target });
        }
        out.push(simple);
        return Ok(());
    }
    // `getent shadow` lee /etc/shadow: para las reglas de rutas es lo mismo que abrirlo.
    if prog == "getent" {
        for a in args.iter().filter(|a| matches!(a.text.as_str(), "shadow" | "gshadow")) {
            simple.redirs.push(Redir { op: "<".into(), target: Word { text: format!("/etc/{}", a.text), ..Default::default() } });
        }
    }
    // Ejecutores cuyas opciones son dificiles de separar, o que corren en OTRO host (ssh):
    // no se intenta analizar, se marca oculto.
    // kubectl/oc: `exec POD -- programa args` corre ese programa en el pod, y se revisa como
    // cualquier otro (es un envoltorio). rsh, debug, attach, port-forward, cp, proxy o un
    // exec sin `--` no se pueden seguir: ocultos.
    if matches!(prog.as_str(), "kubectl" | "oc" | "kubectl.exe") {
        let at = opts::kube_verb(&args, 0);
        let verb = args.get(at).map_or("", |a| a.text.as_str());
        if matches!(verb, "rsh" | "debug" | "attach" | "port-forward" | "cp" | "proxy") {
            simple.hidden = Some(format!("`{prog}` runs a command on a pod that cannot be checked here"));
            out.push(simple);
            return Ok(());
        }
        if verb == "exec" {
            let dash = args.iter().skip(at).position(|a| a.text == "--").map_or(args.len(), |p| p + at);
            if dash + 1 >= args.len() {
                simple.hidden = Some(format!("`{prog} exec` without `-- command` cannot be checked here"));
                out.push(simple);
                return Ok(());
            }
            return wrap(simple, args[dash + 1..].to_vec(), out, depth);
        }
    }
    // docker/podman/nerdctl exec [opciones] CONTENEDOR programa args (y `docker compose exec
    // SERVICIO programa`): el programa se revisa aparte. Una opcion desconocida (no se sabe
    // si lleva valor) lo deja oculto.
    if matches!(prog.as_str(), "docker" | "podman" | "nerdctl" | "docker-compose") {
        let verb = |key: &str, from: usize| opts::global(key).map_or(Ok(from), |o| o.first(&args, from));
        let mut at = verb(&prog, 0);
        if let (Ok(i), false) = (&at, prog == "docker-compose") {
            match args.get(*i).map(|a| a.text.as_str()) {
                Some("compose") => at = verb("docker compose", i + 1),
                Some("container") => at = Ok(i + 1),
                _ => {}
            }
        }
        let mut i = match at {
            Ok(i) => i,
            Err(opt) => {
                if args.iter().any(|a| a.text == "exec") {
                    simple.hidden = Some(format!("`{prog} {opt}`: cannot tell which command runs"));
                }
                out.push(simple);
                return Ok(());
            }
        };
        if args.get(i).is_some_and(|a| a.text == "exec") {
            const VAL: &[&str] = &["-e", "--env", "--env-file", "-u", "--user", "-w", "--workdir", "--detach-keys", "--index"];
            const FLAG: &[&str] = &["-i", "-t", "-it", "-ti", "-d", "-T", "--interactive", "--tty", "--detach", "--privileged", "--no-TTY"];
            i += 1;
            while i < args.len() && args[i].text.starts_with('-') {
                let t = args[i].text.as_str();
                let name = t.split('=').next().unwrap_or(t);
                if VAL.contains(&name) {
                    i += if t.contains('=') { 1 } else { 2 };
                } else if FLAG.contains(&t) {
                    i += 1;
                } else {
                    simple.hidden = Some(format!("`{prog} exec {t}`: cannot tell which command runs"));
                    out.push(simple);
                    return Ok(());
                }
            }
            // args[i] es el contenedor o servicio; lo que sigue, el comando.
            if i + 1 >= args.len() {
                out.push(simple);
                return Ok(());
            }
            return wrap(simple, args[i + 1..].to_vec(), out, depth);
        }
    }
    // `ip netns exec NS programa ...` corre un comando dentro de un namespace.
    if prog == "ip" {
        if let Some(i) = args.iter().position(|a| a.text == "exec") {
            if args[..i].iter().any(|a| a.text == "netns") {
                let inner = Simple { argv: args.get(i + 2..).map(|x| x.to_vec()).unwrap_or_default(), ..Default::default() };
                simple.wrapper = true;
                out.push(simple);
                if !inner.argv.is_empty() {
                    inner_expand(inner, out, depth + 1)?;
                }
                return Ok(());
            }
        }
    }
    const OPAQUE: &[&str] = &["systemd-run", "unshare", "nsenter", "setpriv", "capsh", "ssh", "scp", "sftp", "sshpass", "rsync", "at", "batch"];
    if OPAQUE.contains(&prog.as_str()) {
        simple.hidden = Some(format!("`{prog}` can run a command that cannot be checked here"));
        out.push(simple);
        return Ok(());
    }

    if SHELLS.contains(&prog.as_str()) || prog == "busybox" && args.first().is_some_and(|a| SHELLS.contains(&a.text.as_str())) {
        let mut script: Option<&Word> = None;
        let mut positional = false;
        let mut it = args.iter().peekable();
        while let Some(a) = it.next() {
            if a.text == FROM_STDIN {
                simple.hidden = Some("`xargs` gives the shell a command that is only known at run time".into());
                break;
            }
            let short = a.text.len() > 1 && a.text.starts_with(['-', '+']) && !a.text.starts_with("--");
            if short && a.text.starts_with('-') && a.text.contains('c') {
                // `-co pipefail SCRIPT`: el nombre de la opcion va antes.
                if a.text.contains(['o', 'O']) {
                    it.next();
                }
                script = it.next();
                // `-c -x SCRIPT`, `-c -- SCRIPT`: siguen siendo opciones.
                while script.is_some_and(|w| !w.dynamic && w.text.starts_with(['-', '+']) && w.text.len() > 1) {
                    if script.is_some_and(|w| !w.text.starts_with("--") && w.text.ends_with(['o', 'O'])) {
                        it.next();
                    }
                    script = it.next();
                }
                break;
            }
            // `-o pipefail`, `-O extglob`, `--rcfile F`: llevan un valor.
            if (short && a.text.ends_with(['o', 'O'])) || matches!(a.text.as_str(), "--rcfile" | "--init-file") {
                it.next();
                continue;
            }
            if short {
                continue;
            }
            if !a.text.starts_with('-') && !SHELLS.contains(&a.text.as_str()) {
                positional = true;
                break;
            }
        }
        match script {
            Some(w) if w.dynamic => simple.hidden = Some("the shell script comes from a variable".into()),
            Some(w) => {
                script_parse(&w.text, out, depth + 1)?;
                // Lo de adentro ya se reviso: la shell es solo el envoltorio.
                simple.wrapper = true;
            }
            None if !positional => {
                let fed = stdin_piped || simple.redirs.iter().any(|r| r.op.starts_with('<'));
                if fed {
                    simple.hidden = Some("piping or redirecting into a shell hides the real command".into());
                }
            }
            None => {}
        }
        out.push(simple);
        return Ok(());
    }

    match prog.as_str() {
        "eval" => {
            if args.iter().any(|a| a.dynamic) {
                simple.hidden = Some("`eval` of a variable".into());
            } else {
                let joined: Vec<String> = args.iter().map(|a| a.text.clone()).collect();
                let chars: Vec<char> = joined.join(" ").chars().collect();
                parse_into(&chars, out, depth + 1)?;
            }
            out.push(simple);
        }
        "find" => {
            let mut k = 0;
            while k < args.len() {
                if matches!(args[k].text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                    let start = k + 1;
                    let mut end = start;
                    while end < args.len() && args[end].text != ";" && args[end].text != "+" {
                        end += 1;
                    }
                    let inner = Simple { argv: args[start..end].to_vec(), ..Default::default() };
                    if !inner.argv.is_empty() {
                        inner_expand(inner, out, depth + 1)?;
                    }
                    k = end;
                }
                k += 1;
            }
            out.push(simple);
        }
        _ => out.push(simple),
    }
    Ok(())
}

/// Si `prog` es un envoltorio, donde empieza el comando de adentro (`args.len()` si no hay).
/// `Err` con la opcion que no se conoce: no se sabe si la palabra que sigue es su valor.
fn wrapped_at(prog: &str, args: &[Word]) -> Option<Result<usize, String>> {
    let (known, before) = opts::wrapper(prog)?;
    let mut i = match known.first(args, 0) {
        Ok(i) => i,
        Err(e) => return Some(Err(e)),
    };
    if prog == "env" {
        while args.get(i).is_some_and(|a| a.text == "-" || is_assignment(a)) {
            i += 1;
        }
    }
    // timeout DURACION cmd / chroot DIR cmd / flock ARCHIVO cmd / taskset MASK cmd / chrt PRIO cmd
    if before > 0 {
        let numeric = matches!(prog, "timeout" | "taskset" | "chrt");
        if args.get(i).is_some_and(|a| !numeric || a.dynamic || a.text.starts_with(|c: char| c.is_ascii_hexdigit() || c == '.') || a.text == "infinity") {
            i += 1;
        }
    }
    Some(Ok(i.min(args.len())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progs(s: &str) -> Vec<String> {
        parse(s).unwrap().iter().map(|c| c.program().to_string()).collect()
    }

    fn argv(c: &Simple) -> Vec<&str> {
        c.argv.iter().map(|w| w.text.as_str()).collect()
    }

    fn argvs(s: &str) -> Vec<Vec<String>> {
        parse(s).unwrap().iter().map(|c| c.argv.iter().map(|w| w.text.clone()).collect()).collect()
    }

    #[test]
    fn splits_operators() {
        assert_eq!(progs("ls -la | grep x && echo ok; df -h || true & uptime"), ["ls", "grep", "echo", "df", "true", "uptime"]);
    }

    #[test]
    fn enters_substitutions() {
        let p = progs("echo $(rm -rf /tmp/x) `shutdown now` \"$(reboot)\"");
        assert!(p.contains(&"rm".to_string()));
        assert!(p.contains(&"shutdown".to_string()));
        assert!(p.contains(&"reboot".to_string()));
        assert!(progs("diff <(cat a) <(mkfs /dev/sda)").contains(&"mkfs".to_string()));
    }

    #[test]
    fn enters_wrappers_and_shells() {
        let p = progs("sudo -u root timeout 5 sh -c 'cd /; rm -rf x'");
        assert!(p.contains(&"rm".to_string()) && p.contains(&"cd".to_string()));
        assert!(progs("find . -name '*.log' -exec rm -f {} \\;").contains(&"rm".to_string()));
        assert!(progs("ls | xargs -n1 shred").contains(&"shred".to_string()));
        assert!(progs("FOO=1 env BAR=2 nohup reboot").contains(&"reboot".to_string()));
        assert!(progs("eval 'shutdown -h now'").contains(&"shutdown".to_string()));
    }

    #[test]
    fn quotes_hide_nothing() {
        let c = parse("'r''m' \"-rf\" /").unwrap();
        assert_eq!(c[0].program(), "rm");
        assert_eq!(c[0].args()[0].text, "-rf");
        assert_eq!(parse("r\\m -rf /").unwrap()[0].program(), "rm");
    }

    #[test]
    fn marks_hidden() {
        assert!(parse("$CMD -rf /").unwrap()[0].hidden.is_some());
        // Las llaves se expanden: las reglas ven el `rm -rf /`.
        assert_eq!(argvs("{rm,-rf,/}")[0], ["rm", "-rf", "/"]);
        assert!(parse("echo cm0= | base64 -d | bash").unwrap()[2].hidden.is_some());
        assert!(parse("sh < script.sh").unwrap()[0].hidden.is_some());
        assert!(parse("bash script.sh").unwrap()[0].hidden.is_none());
    }

    #[test]
    fn redirections() {
        let c = parse("cat a 2>/dev/null > out.txt 2>&1").unwrap();
        assert_eq!(c[0].redirs.len(), 2);
        assert!(!c[0].redirs[0].writes_file());
        assert!(c[0].redirs[1].writes_file());
        assert!(parse("cat <<EOF\nx\nEOF").is_err());
    }

    #[test]
    fn errors_on_unbalanced() {
        assert!(parse("echo 'abc").is_err());
        assert!(parse("echo $(ls").is_err());
    }

    /// Un espacio Unicode colgaba el parser (palabra vacia sin avanzar). Ahora es parte de la
    /// palabra, como en bash.
    #[test]
    fn unicode_space_is_part_of_the_word() {
        let c = parse("ls\u{00a0}-la \u{2003}x").unwrap();
        assert_eq!(c.len(), 1);
        let argv: Vec<&str> = c[0].argv.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(argv, ["ls\u{00a0}-la", "\u{2003}x"]);
    }

    /// Una variable con un texto fijo vale ese texto, partido en palabras si no tiene comillas.
    #[test]
    fn literal_variables() {
        let c = parse("C='--context=prod -n web'; oc $C get pods").unwrap();
        assert_eq!(argv(&c[0]), ["oc", "--context=prod", "-n", "web", "get", "pods"]);
        let c = parse("N=/usr/lib/nagios/check_nrpe; $N -H x").unwrap();
        assert_eq!(c[0].program(), "check_nrpe");
        assert!(c[0].hidden.is_none());
        let c = parse("P='a b'; grep \"$P\" f").unwrap();
        assert_eq!(argv(&c[0]), ["grep", "a b", "f"]);
        // encadenadas
        let c = parse("A=web; B=\"-n $A\"; oc $B get pods").unwrap();
        assert_eq!(argv(&c[0]), ["oc", "-n", "web", "get", "pods"]);
        // `X=rm; $X -rf y` ahora se ve como lo que es
        assert_eq!(parse("X=rm; $X -rf y").unwrap()[0].program(), "rm");
    }

    /// Lo que puede cambiar la variable (o la usa antes) la deja sin resolver.
    #[test]
    fn variables_that_change_stay_unknown() {
        for cmd in [
            "$X; X=ls",
            "true && X=ls; $X",
            "if a; then X=ls; fi; $X",
            "X=ls | true; $X",
            "X=ls; read X; $X",
            "X=ls; unset X; $X",
            "X=ls; X+=x; $X",
            "X=ls; X[0]=rm; $X",
            "X=ls; : ${X:=rm}; $X",
            "X=ls; declare -n R=X; R=rm; $X",
            "X=ls; source f; $X",
            "X=ls; printf -v X rm; $X",
            "X=ls; (( X=1 )); $X",
            "X=ls; $(X=rm); $X",
            "X=ls; while :; do $X; X=rm; done",
            "X=ls cat; $X",
            "X=ls; mapfile X < f; $X",
        ] {
            let c = parse(cmd).unwrap();
            // o queda oculto, o `rm` aparece como uno de los valores posibles y se revisa
            let rm = c.iter().any(|s| !s.argv.is_empty() && s.program() == "rm");
            assert!(rm || c.iter().any(|s| s.hidden.is_some()), "should stay unknown: {cmd} -> {:?}", c.iter().map(argv).collect::<Vec<_>>());
        }
    }

    /// Con varios textos fijos posibles, quedan todos los comandos: se revisa cada uno.
    #[test]
    fn variables_with_several_values() {
        assert_eq!(argvs("X=ls; X=rm; $X"), [vec!["ls"], vec!["rm"]]);
        assert_eq!(argvs("for c in -a -b; do ls $c; done"), [vec!["ls", "-a"], vec!["ls", "-b"]]);
        assert_eq!(argvs("X=ls; for X in rm; do $X; done"), [vec!["ls"], vec!["rm"]]);
        assert_eq!(argvs("X=ls; f(){ X=rm; }; f; $X"), [vec!["f"], vec!["ls"], vec!["rm"]]);
        assert_eq!(argvs("X=ls; ( X=rm ); $X"), [vec!["ls"], vec!["rm"]]);
        // muchas combinaciones: no se resuelve
        let c = parse("for a in 1 2 3 4 5; do for b in 1 2 3 4 5; do $a$b; done; done").unwrap();
        assert!(c.iter().any(|s| s.hidden.is_some()));
    }

    #[test]
    fn functions_case_and_tests() {
        let c = parse("chk() { echo $1; oc get ns $1; }; chk a; chk b").unwrap();
        assert_eq!(c.iter().filter(|s| s.func).count(), 2);
        // `command` saltea la funcion, un envoltorio corre el programa de verdad
        let c = parse("touch() { :; }; command touch x; timeout 5 touch y").unwrap();
        assert!(c.iter().filter(|s| s.program() == "touch").all(|s| !s.func));
        // definida solo si algo pasa
        let c = parse("if a; then touch() { :; }; fi; touch x").unwrap();
        assert!(!c.iter().any(|s| s.func));
        // llamada antes de definirla
        let c = parse("f; f() { :; }").unwrap();
        assert!(!c.iter().any(|s| s.func));
        let c = parse("for i in 1 2; do s=$(oc get x); case $s in Done|Failed) break;; *) sleep 5;; esac; done").unwrap();
        assert_eq!(progs("for i in 1 2; do s=$(oc get x); case $s in Done|Failed) break;; *) sleep 5;; esac; done"), ["oc", "break", "sleep"]);
        assert!(c.iter().all(|s| s.hidden.is_none()));
        assert_eq!(progs("case \"$x\" in (a) ls;; esac; pwd"), ["ls", "pwd"]);
        assert_eq!(progs("[[ -f a && $b > c ]] && ls"), ["[[", "ls"]);
        assert_eq!(progs("[ -f a ] && ls"), ["[", "ls"]);
        assert!(parse("[ -f a ]").unwrap()[0].hidden.is_none());
        assert_eq!(progs("while true; do for x in a b; do echo $x; done; done"), ["true", "echo", "echo"]);
    }

    /// `$((x))`, `${a[x]}`, `${s:x}` y `[[ $x -eq 1 ]]` evaluan `x`, y `a[$(cmd)]` en su
    /// valor corre `cmd`: solo pasan sin nota con numeros seguros.
    #[test]
    fn arithmetic() {
        let note = |cmd: &str| parse(cmd).unwrap().iter().any(|s| s.note.is_some());
        for cmd in [
            "x=$(echo 'a[$(touch p)]'); echo $((x))",
            "echo $((ls))",
            "read n; echo $((n+1))",
            "echo ${a[x]}",
            "read y; echo ${s:y}",
            "read z; [[ $z -eq 1 ]]",
            "echo $[x]",
            "read v; a[v]=1",
            "echo $(( $(cat f) ))",
            "echo $(( $1 + 1 ))",
        ] {
            assert!(note(cmd), "should have a note: {cmd}");
        }
        for cmd in [
            "n=0; for i in 1 2; do n=$((n+1)); done; echo $n",
            "s=$(date +%s%N); echo $(( ($(date +%s%N)-s)/1000000 ))",
            "echo $((16#ff + 3))",
            "echo ${s:6:2} ${#s}",
            "[ \"$x\" -eq 1 ]",
            "[[ 2 -gt 1 ]]",
        ] {
            assert!(!note(cmd), "should not have a note: {cmd}");
        }
        // `$((reboot))` es aritmetica, no un comando
        assert!(!progs("echo $((reboot))").contains(&"reboot".to_string()));
        assert!(progs("echo $(( $(reboot) ))").contains(&"reboot".to_string()));
    }

    /// Lo que esta afuera de unas comillas, llaves o backticks para bash tiene que estar afuera
    /// tambien aca: si no, un comando queda escondido como si fuera texto.
    #[test]
    fn reads_quotes_like_bash() {
        for cmd in [
            r#"echo "$'"; reboot; echo "'""#,
            r"echo `echo \'; reboot; echo \'`",
            r#"echo ${x:-"}"}; reboot #""#,
            "cat <(true)#; reboot",
            "[[ x == @($(reboot)) ]]",
            "echo @(a|`reboot`)",
            "[[ a || reboot ]]",
            "[[ -n a && ! reboot ]]",
            "[[ a =~ x|reboot ]]",
            "[[ ; reboot; ? ]]",
            "((reboot))",
            r#"echo "${x:-'$(reboot)'}""#,
            r#"echo ${x:-"'$(reboot)'"}"#,
            "echo ${x:-<(reboot)}",
            "echo $(( '$(reboot)' ))",
            r#"echo "$(case x in a) reboot;; esac)""#,
            r#"echo "$(case x in (a) echo;; *) reboot;; esac)""#,
            "echo $(echo a # ' )\n reboot; echo ')",
            "[[ a # '\n ]]; reboot #'",
            r#"$"reboot""#,
            r"echo $'\''; reboot; echo '",
            "echo $$'a'; reboot; echo 'b'",
        ] {
            let seen = match parse(cmd) {
                Err(_) => true,
                Ok(c) => c.iter().any(|s| s.hidden.is_some() || s.program() == "reboot"),
            };
            assert!(seen, "hides a command: {cmd} -> {:?}", argvs(cmd));
        }
        // Donde cada shell lee otra cosa, no se analiza.
        for cmd in [r#"echo "${x:-'}"; reboot; echo "'}""#, "cat 0<<X\nx\nX", "echo $['] '; reboot; echo ' ']"] {
            assert!(parse(cmd).is_err(), "{cmd}");
        }
        assert_eq!(argvs(r"echo $'\x72m' $'-\162f'")[0], ["echo", "rm", "-rf"]);
        // Lo comun se lee igual que antes.
        assert_eq!(argvs(r#"echo "it's" 'a "b"' "${x:-it}" # reboot"#).len(), 1);
        assert_eq!(progs("n=$(grep -c case f); echo $(echo esac)"), ["grep", "echo", "echo"]);
        assert_eq!(progs("(( i++ )); (( n > 1 )) && ls"), ["((", "((", "ls"]);
        assert_eq!(argvs("diff --a=x <(ls a) <(ls b)").last().unwrap(), &["diff", "--a=x", "<(...)", "<(...)"]);
        assert_eq!(argvs(r#"sh -c "echo \"\$(ls)\"""#).len(), 3);
        assert_eq!(argvs("ls\r\npwd\r\n"), [["ls"], ["pwd"]]);
        assert!(suspicious_char("ls\r\npwd").is_none() && suspicious_char("echo a\r#; reboot").is_some());
    }

    /// El comando de adentro se encuentra aunque el envoltorio tenga opciones con valor, y el
    /// verbo de docker y kubectl tambien; si no se puede saber, queda oculto.
    #[test]
    fn finds_the_command_behind_options() {
        for cmd in [
            "xargs --process-slot-var X reboot",
            "sudo --chdir /tmp reboot",
            "watch -d reboot",
            "watch 'ls; reboot'",
            "flock /l -c 'ls; reboot'",
            "flock -n /l reboot",
            "time -p reboot",
            "time -f %e reboot",
            "timeout -k 5 10 reboot",
            "env -i A=1 reboot",
            "env '-Sls reboot'",
            "pkexec --user root reboot",
            "chrt -i reboot",
            "nice -5 reboot",
            "xargs --whatever x reboot",
            "docker --log-level info exec web reboot",
            "docker container exec web reboot",
            "docker --whatever x exec web reboot",
            "docker compose -p x exec web reboot",
            "kubectl --cache-dir x exec pod -- reboot",
            "perl -ne 'system(1)' f",
            "python3 -Ic 'x'",
            "node --eval=x",
        ] {
            let c = parse(cmd).unwrap();
            assert!(c.iter().any(|s| s.hidden.is_some() || s.program() == "reboot"), "{cmd} -> {:?}", argvs(cmd));
        }
        // Una palabra que solo se parece a un verbo no esconde nada.
        for cmd in ["kubectl -n proxy get pods", "oc logs debug", "kubectl get pods -l app=cp", "timeout 5 ls", "xargs -0 -n1 ls", "xargs -I{} ls {}", "sudo -n -u root ls"] {
            assert!(parse(cmd).unwrap().iter().all(|s| s.hidden.is_none()), "{cmd}");
        }
        assert_eq!(progs("watch -n 2 oc get pods"), ["watch", "oc"]);
    }

    /// Las palabras que recibe el programa de verdad: llaves, `$(echo x)` y lo que agrega xargs.
    #[test]
    fn words_the_program_gets() {
        let last = |c: &str| argvs(c).last().unwrap().join(" ");
        assert_eq!(last("cat /etc/{shadow,x}"), "cat /etc/shadow /etc/x");
        assert_eq!(last("{rm,-rf,/x}"), "rm -rf /x");
        assert_eq!(last("rm -{r,f}{a..c} x"), "rm -ra -rb -rc -fa -fb -fc x");
        assert_eq!(last("ls a{b,c{d,e}}f {x} {1..3} {a,b"), "ls abf acdf acef {x} 1 2 3 {a,b");
        assert_eq!(last("ls '{a,b}' \"{a,b}\" a\\{b,c} {a..}"), "ls {a,b} {a,b} a{b,c} {a..}");
        assert_eq!(argvs("touch f{1..5000}")[0].len(), 12);
        assert_eq!(last("rm $(echo -rf) x"), "rm -rf x");
        assert_eq!(last("rm `echo -r -f` x"), "rm -r -f x");
        assert_eq!(last("ls $(printf %s '-la x')"), "ls -la x");
        assert_eq!(last("ls \"$(echo a  b)\""), "ls a b");
        // Lo que no se sabe, o no siempre corre, queda sin resolver.
        for c in ["ls $(echo -n a)", "ls $(echo $z)", "ls $(false || echo a)", "ls $(if x; then echo a; fi)", "ls $(echo a | rev)", "ls $(echo *)"] {
            assert_eq!(last(c), "ls $(...)", "{c}");
        }
        assert_eq!(last("echo -rf /srv | xargs rm"), "rm -rf /srv");
        assert_eq!(last("echo x | xargs -I{} cat /etc/{}"), "cat /etc/x");
        assert_eq!(last("ls | xargs -n1 cat"), "cat $(stdin)");
        assert_eq!(last("ls | xargs -I % cat a/%"), "cat a/$(stdin)");
        assert_eq!(argvs("X={a,b}; ls")[0], ["ls"]);
        assert!(parse("{a..z}{a..z}{a..z} x").unwrap().iter().any(|c| c.hidden.is_some()));
        assert!(parse("ls > {a,b}").is_err());
        assert!(parse("ls | xargs sh").unwrap().iter().any(|c| c.hidden.is_some()));
        for c in [
            "bash -o pipefail -c reboot", "bash +x -c reboot", "bash -eo pipefail -c reboot", "bash -c -x reboot", "bash -co pipefail reboot",
            "bash --rcfile /x -c reboot", "su -lc reboot", "script -qc reboot /dev/null", "script --com=reboot /dev/null",
        ] {
            assert!(progs(c).contains(&"reboot".to_string()), "{c} -> {:?}", argvs(c));
        }
    }

    /// Una linea hecha para trabar o voltear la app no lo logra.
    #[test]
    fn hostile_input_ends_fast() {
        let start = std::time::Instant::now();
        for piece in ["$(", "${", "`", "\"$(", "{", "{a,", "{a,b}", "((", "$((", "<(", "[[ (", "case x in a) ", "if ", "f() { ", "\\", "$'", "sh -c '", "a=$(echo "] {
            let line = piece.repeat(5_000);
            let _ = parse(&line);
            let _ = parse(&format!("echo {line}"));
        }
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    }

    #[test]
    fn risky_environment() {
        for cmd in ["BASH_ENV='$(touch p)' bash -c ls", "export LD_PRELOAD=/tmp/x.so", "GIT_SSH_COMMAND=x git ls-remote u", "env PAGER=x git log"] {
            assert!(parse(cmd).unwrap().iter().any(|s| s.note.is_some()), "{cmd}");
        }
        assert!(parse("GIT_TERMINAL_PROMPT=0 git ls-remote u; IFS=: read a b").unwrap().iter().all(|s| s.note.is_none()));
    }
}
