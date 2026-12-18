//! Los shaders de los diseños ya compilados, para no compilarlos de nuevo en cada pestaña.
//!
//! Compilar uno grande con d3dcompiler tarda de uno a veinte segundos, y mientras tanto la pestaña
//! muestra el splash sin su dibujo. La clave es el SHA-256 del texto entero (common.hlsl, los
//! `params`, el archivo y lo que Etherm le agrega), la funcion y el perfil: cualquier cambio en el
//! diseño es otra clave, y lo viejo queda hasta que se lo lleva la poda.
//!
//! - En memoria, para todas las pestañas del proceso (las de Ethereon son un solo `--embed`). Si dos
//!   piden el mismo a la vez, la segunda espera a la primera en vez de compilarlo otra vez.
//! - En disco, `%LOCALAPPDATA%\Etherm\shader-cache` (o `<ETHERM_CONFIG_DIR>\shader-cache`, que las
//!   pruebas nunca tocan la del usuario): sirve al abrir Etherm de nuevo, y `--check-design` la deja
//!   lista para cuando se abra la pestaña. No es nada de seguridad: el codigo de los diseños ya es un
//!   archivo que cualquiera puede editar.
//!
//! Los errores no se guardan: un shader que no compila se vuelve a intentar.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};

use sha2::{Digest, Sha256};

/// Cuantos archivos quedan en disco como mucho (cada uno pesa de 10 a 200 KB).
const KEEP: usize = 256;

type Key = [u8; 32];

#[derive(Default)]
struct Shared {
    done: HashMap<Key, Vec<u8>>,
    busy: HashSet<Key>,
}

fn shared() -> &'static (Mutex<Shared>, Condvar) {
    static S: OnceLock<(Mutex<Shared>, Condvar)> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn key(src: &str, entry: &str, target: &str) -> Key {
    let mut h = Sha256::new();
    // Si cambia como se compila (las banderas de render.rs), todo lo de antes deja de valer.
    h.update(b"etherm-dxbc-1\0");
    for part in [entry, target, src] {
        h.update(part.len().to_le_bytes());
        h.update(part.as_bytes());
    }
    h.finalize().into()
}

fn dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("etherm-test-shader-cache-{}", std::process::id())));
    }
    match std::env::var_os("ETHERM_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => Some(PathBuf::from(d).join("shader-cache")),
        None => std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Etherm").join("shader-cache")),
    }
}

fn file(dir: &std::path::Path, k: &Key) -> PathBuf {
    dir.join(format!("{}.dxbc", k.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

/// Un DXBC empieza asi; lo que no, es un archivo cortado o ajeno.
fn looks_right(b: &[u8]) -> bool {
    b.len() > 32 && b.starts_with(b"DXBC")
}

fn read(k: &Key) -> Option<Vec<u8>> {
    let b = std::fs::read(file(&dir()?, k)).ok()?;
    looks_right(&b).then_some(b)
}

fn write(k: &Key, b: &[u8]) {
    let Some(d) = dir() else { return };
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    // Primero a un archivo propio y despues el nombre: otro proceso nunca lee uno a medias.
    let path = file(&d, k);
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, b).is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    prune(&d);
}

/// Deja los `KEEP` mas nuevos.
fn prune(d: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "dxbc"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if all.len() <= KEEP {
        return;
    }
    all.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (_, p) in all.drain(KEEP..) {
        let _ = std::fs::remove_file(p);
    }
}

/// Lo compilado de `src`: de la memoria, del disco o de `compile`, que corre una sola vez por clave
/// aunque lo pidan varios hilos juntos.
pub fn get_or(src: &str, entry: &str, target: &str, compile: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    let k = key(src, entry, target);
    let (lock, cv) = shared();
    {
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(b) = s.done.get(&k) {
                return Ok(b.clone());
            }
            if !s.busy.contains(&k) {
                break;
            }
            s = cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.busy.insert(k);
    }
    let r = read(&k).map(Ok).unwrap_or_else(|| {
        let r = compile();
        if let Ok(b) = &r {
            write(&k, b);
        }
        r
    });
    let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
    s.busy.remove(&k);
    if let Ok(b) = &r {
        s.done.insert(k, b.clone());
    }
    cv.notify_all();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    fn dxbc(tag: u8) -> Vec<u8> {
        let mut v = b"DXBC".to_vec();
        v.extend(std::iter::repeat(tag).take(60));
        v
    }

    /// Una clave por texto, funcion y perfil; un cambio en cualquiera es otra.
    #[test]
    fn every_part_counts() {
        let a = key("x", "main", "ps_5_0");
        assert_eq!(a, key("x", "main", "ps_5_0"));
        assert_ne!(a, key("y", "main", "ps_5_0"));
        assert_ne!(a, key("x", "update", "ps_5_0"));
        assert_ne!(a, key("x", "main", "cs_5_0"));
        // Las partes no se corren de una a otra.
        assert_ne!(key("ab", "c", "t"), key("b", "ac", "t"));
    }

    /// Varios hilos con el mismo shader: se compila una vez y todos reciben lo mismo. Uno que falla no
    /// queda guardado.
    #[test]
    fn compiles_once_and_forgets_failures() {
        let src = format!("// prueba {:?} {}", std::thread::current().id(), std::process::id());
        let runs = Arc::new(AtomicU32::new(0));
        let hs: Vec<_> = (0..6)
            .map(|_| {
                let (src, runs) = (src.clone(), runs.clone());
                std::thread::spawn(move || {
                    get_or(&src, "only-in-memory", "test", || {
                        runs.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        Ok(dxbc(7))
                    })
                })
            })
            .collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), Ok(dxbc(7)));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        let bad = format!("{src} malo");
        assert!(get_or(&bad, "e", "t", || Err("no".into())).is_err());
        assert_eq!(get_or(&bad, "e", "t", || Ok(dxbc(1))), Ok(dxbc(1)));
    }

    /// Lo que no parece un DXBC no se usa.
    #[test]
    fn only_dxbc_counts() {
        assert!(looks_right(&dxbc(0)));
        assert!(!looks_right(b"DXBC"));
        assert!(!looks_right(&[0u8; 64]));
    }
}
