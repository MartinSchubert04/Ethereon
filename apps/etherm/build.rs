// Icono y manifiesto (escala por monitor, UTF-8) dentro del exe, los shaders ya compilados (asi
// Etherm no llama a D3DCompile al arrancar, ~35 ms) y la ConPTY de Windows Terminal al lado del
// exe: el ConPTY de Windows descarta Sixel (ver apps/ethereon/src-tauri/conpty).
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=etherm.rc");
    println!("cargo:rerun-if-changed=etherm.ico");
    println!("cargo:rerun-if-changed=etherm.manifest");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    embed_resource::compile("etherm.rc", embed_resource::NONE).manifest_optional().unwrap();
    shaders::build();

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // OUT_DIR = target/<perfil>/build/etherm-<hash>/out
    let Some(dir) = out.ancestors().nth(3) else { return };
    let src = manifest_dir().join("../ethereon/src-tauri/conpty");
    for f in ["conpty.dll", "OpenConsole.exe"] {
        let (from, to) = (src.join(f), dir.join(f));
        println!("cargo:rerun-if-changed={}", from.display());
        let stale = match (std::fs::metadata(&from), std::fs::metadata(&to)) {
            (Ok(a), Ok(b)) => a.len() != b.len(),
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if stale {
            let _ = std::fs::copy(&from, &to);
        }
    }
}

/// La carpeta del paquete al correr (no `env!`, que queda fija al compilar el script: con un
/// target compartido entre worktrees, el script de otro worktree buscaba los shaders alla).
fn manifest_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default())
}

/// Compila los shaders de src/shaders con el d3dcompiler_47.dll de Windows. Si falla, deja los
/// archivos vacios y render.rs los compila al arrancar.
mod shaders {
    use std::ffi::{c_void, CString};
    use std::path::PathBuf;

    #[cfg(windows)]
    #[link(name = "d3dcompiler_47", kind = "raw-dylib")]
    extern "system" {
        fn D3DCompile(src: *const c_void, len: usize, name: *const i8, defines: *const c_void, include: *const c_void, entry: *const i8, target: *const i8, flags1: u32, flags2: u32, code: *mut *mut c_void, errors: *mut *mut c_void) -> i32;
    }

    /// ID3DBlob: QueryInterface, AddRef, Release, GetBufferPointer, GetBufferSize.
    #[repr(C)]
    struct BlobVtbl {
        _qi: usize,
        _add: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        ptr: unsafe extern "system" fn(*mut c_void) -> *const u8,
        size: unsafe extern "system" fn(*mut c_void) -> usize,
    }

    #[cfg(windows)]
    fn compile(src: &str, entry: &str, target: &str) -> Option<Vec<u8>> {
        let (e, t) = (CString::new(entry).ok()?, CString::new(target).ok()?);
        let mut code: *mut c_void = std::ptr::null_mut();
        let mut errors: *mut c_void = std::ptr::null_mut();
        unsafe {
            // D3DCOMPILE_OPTIMIZATION_LEVEL3, igual que en render.rs.
            let hr = D3DCompile(src.as_ptr() as *const c_void, src.len(), std::ptr::null(), std::ptr::null(), std::ptr::null(), e.as_ptr(), t.as_ptr(), 1 << 15, 0, &mut code, &mut errors);
            for blob in [errors] {
                if !blob.is_null() {
                    let vt = &**(blob as *mut *const BlobVtbl);
                    let msg = std::slice::from_raw_parts((vt.ptr)(blob), (vt.size)(blob));
                    println!("cargo:warning=shader {entry}: {}", String::from_utf8_lossy(msg).trim());
                    (vt.release)(blob);
                }
            }
            if hr < 0 || code.is_null() {
                return None;
            }
            let vt = &**(code as *mut *const BlobVtbl);
            let out = std::slice::from_raw_parts((vt.ptr)(code), (vt.size)(code)).to_vec();
            (vt.release)(code);
            Some(out)
        }
    }

    #[cfg(not(windows))]
    fn compile(_: &str, _: &str, _: &str) -> Option<Vec<u8>> {
        None
    }

    pub fn build() {
        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let dir = super::manifest_dir().join("src/shaders");
        for (file, entries) in [("cells.hlsl", [("cells_vs", "vs", "vs_4_0"), ("cells_ps", "ps", "ps_4_0")]), ("ui.hlsl", [("ui_vs", "qvs", "vs_4_0"), ("ui_ps", "qps", "ps_4_0")])] {
            let path = dir.join(file);
            println!("cargo:rerun-if-changed={}", path.display());
            let src = std::fs::read_to_string(&path).unwrap_or_default();
            for (name, entry, target) in entries {
                let bytes = compile(&src, entry, target).unwrap_or_default();
                std::fs::write(out.join(format!("{name}.cso")), bytes).unwrap();
            }
        }
    }
}
