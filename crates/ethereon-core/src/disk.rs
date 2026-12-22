//! Reemplazar un archivo local sin que un corte de luz lo deje a medias: el vault, la clave de
//! arranque y `config.json`.
//!
//! Escribir al lado y renombrar no alcanza: Windows y Linux pueden dejar el nombre nuevo en el
//! disco antes que el contenido, y despues del corte el archivo tiene ceros. Por eso el contenido
//! baja al disco (`sync_all`) antes de renombrar.

use std::io::Write;
use std::path::{Path, PathBuf};

/// El temporal de `path`, en la misma carpeta (renombrar entre discos no es atomico).
fn beside(path: &Path) -> PathBuf {
    path.with_extension("tmp")
}

/// Deja `data` en `path`. Si algo falla, el archivo que estaba queda como estaba. Quien llama se
/// encarga de que no haya dos escrituras del mismo archivo a la vez.
pub fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = beside(path);
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()
    })();
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // En Linux el nombre nuevo tambien hay que bajarlo; NTFS lo tiene en su diario.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.json");
        replace(&p, b"uno").unwrap();
        replace(&p, b"dos").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"dos");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Si no se puede poner en su lugar, lo que estaba sigue y no queda el temporal.
    #[test]
    fn a_failure_keeps_what_was_there() {
        let dir = tempfile::tempdir().unwrap();
        // El destino es una carpeta con algo adentro: el renombrado falla.
        let p = dir.path().join("a.json");
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("x"), b"x").unwrap();
        assert!(replace(&p, b"nuevo").is_err());
        assert_eq!(std::fs::read(p.join("x")).unwrap(), b"x");
        assert!(!dir.path().join("a.tmp").exists());
    }
}
