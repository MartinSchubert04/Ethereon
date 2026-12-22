//! Archivo del vault: AES-256-GCM con una clave derivada de la contrasena maestra (Argon2id).
//!
//! Formato (JSON): `{ v, kdf: {m, t, p, salt}, nonce, data }`. `data` es el VaultData
//! serializado y cifrado. Cada guardado usa un nonce nuevo. La cabecera va como datos
//! asociados, asi que cambiar los parametros a mano rompe el descifrado.
//!
//! Copias: antes del primer cambio de cada dia, el archivo como estaba va a
//! `backups/vault-AAAA-MM-DD.json` (los ultimos `COPIES` dias con cambios). Son el mismo archivo
//! cifrado, con la misma contrasena: al cambiarla se borran, porque la vieja las seguiria
//! abriendo. Nunca se vuelve a una copia sin que lo elija la persona: una vieja puede tener
//! reglas mas flojas o el token de un agente ya revocado.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

use crate::model::VaultData;
use crate::Error;

pub type Key = Zeroizing<[u8; 32]>;

#[derive(Clone, Serialize, Deserialize)]
struct Kdf {
    m: u32,
    t: u32,
    p: u32,
    salt: String,
}

#[derive(Serialize, Deserialize)]
struct File {
    v: u32,
    kdf: Kdf,
    nonce: String,
    data: String,
}

/// Cuantas copias diarias se guardan.
const COPIES: usize = 7;

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("sin fuente de azar del sistema");
    b
}

fn derive(password: &str, kdf: &Kdf) -> Result<Key, Error> {
    let salt = B64.decode(&kdf.salt).map_err(|_| Error::Corrupt)?;
    let params = argon2::Params::new(kdf.m, kdf.t, kdf.p, Some(32)).map_err(|_| Error::Corrupt)?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    a.hash_password_into(password.as_bytes(), &salt, key.as_mut()).map_err(|_| Error::Corrupt)?;
    Ok(key)
}

fn aad(kdf: &Kdf) -> Vec<u8> {
    format!("ethereon-vault-v1:{}:{}:{}:{}", kdf.m, kdf.t, kdf.p, kdf.salt).into_bytes()
}

/// Un vault abierto: la clave derivada y los parametros para volver a guardar.
pub struct Unlocked {
    key: Key,
    kdf: Kdf,
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Crea un vault nuevo con la contrasena maestra.
pub fn create(path: &Path, password: &str, mut data: VaultData) -> Result<Unlocked, Error> {
    if password.chars().count() < 8 {
        return Err(Error::Invalid("la contrasena maestra necesita al menos 8 caracteres".into()));
    }
    // 64 MiB y 3 pasadas: ~0.3 s en una PC comun, caro para probar contrasenas.
    let kdf = Kdf { m: 64 * 1024, t: 3, p: 1, salt: B64.encode(random::<16>()) };
    let key = derive(password, &kdf)?;
    if data.audit_key.is_empty() {
        data.audit_key = hex::encode(random::<32>());
    }
    let u = Unlocked { key, kdf };
    u.save(path, &data)?;
    Ok(u)
}

fn read(path: &Path) -> Result<File, Error> {
    serde_json::from_slice(&std::fs::read(path)?).map_err(|_| Error::Corrupt)
}

/// El archivo esta pero no es un vault (cortado, con ceros...). Lo que si tiene la forma y no
/// abre es otra contrasena, o alguien lo cambio: no se puede distinguir.
pub fn damaged(path: &Path) -> bool {
    match read(path) {
        Ok(f) => [&f.nonce, &f.data, &f.kdf.salt].iter().any(|s| B64.decode(s.as_bytes()).map_or(true, |b| b.is_empty())),
        Err(e) => matches!(e, Error::Corrupt),
    }
}

pub fn open(path: &Path, password: &str) -> Result<(Unlocked, VaultData), Error> {
    let f = read(path)?;
    let key = derive(password, &f.kdf)?;
    decrypt(f, key)
}

/// Abre con la clave ya derivada: la que le pasa la version anterior a la nueva al
/// actualizarse (ver `handoff.rs` de la app), sin volver a pedir la contrasena.
pub fn open_with_key(path: &Path, key: Key) -> Result<(Unlocked, VaultData), Error> {
    decrypt(read(path)?, key)
}

fn copies_dir(path: &Path) -> PathBuf {
    path.with_file_name("backups")
}

fn copy_path(path: &Path, day: &str) -> PathBuf {
    copies_dir(path).join(format!("vault-{day}.json"))
}

/// Los dias (`AAAA-MM-DD`) que tienen copia, del mas nuevo al mas viejo.
pub fn copies(path: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(copies_dir(path)) else { return Vec::new() };
    let mut days: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let day = name.strip_prefix("vault-")?.strip_suffix(".json")?;
            is_day(day).then(|| day.to_string())
        })
        .collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days
}

/// `AAAA-MM-DD` y nada mas: el dia forma parte de una ruta.
fn is_day(s: &str) -> bool {
    s.len() == 10 && s.parse::<chrono::NaiveDate>().is_ok()
}

/// Vuelve a la copia de `day`, si la contrasena la abre. El archivo que estaba queda al lado como
/// `vault-replaced-<fecha>.json`, por si se puede rescatar algo.
pub fn restore(path: &Path, day: &str, password: &str) -> Result<(Unlocked, VaultData), Error> {
    if !is_day(day) {
        return Err(Error::Invalid("there is no copy of that day".into()));
    }
    let from = copy_path(path, day);
    let opened = open(&from, password)?;
    let raw = std::fs::read(&from)?;
    if path.exists() {
        std::fs::rename(path, path.with_file_name(format!("vault-replaced-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S"))))?;
    }
    crate::disk::replace(path, &raw)?;
    Ok(opened)
}

fn decrypt(f: File, key: Key) -> Result<(Unlocked, VaultData), Error> {
    let nonce = B64.decode(&f.nonce).map_err(|_| Error::Corrupt)?;
    let ct = B64.decode(&f.data).map_err(|_| Error::Corrupt)?;
    if nonce.len() != 12 {
        return Err(Error::Corrupt);
    }
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).unwrap();
    let pt = cipher
        .decrypt(Nonce::from_slice(&nonce), Payload { msg: &ct, aad: &aad(&f.kdf) })
        .map_err(|_| Error::WrongPassword)?;
    let pt = Zeroizing::new(pt);
    let data: VaultData = serde_json::from_slice(&pt).map_err(|_| Error::Corrupt)?;
    Ok((Unlocked { key, kdf: f.kdf }, data))
}

impl Unlocked {
    /// La clave derivada. Solo para pasarsela a la version nueva al actualizar.
    pub fn key(&self) -> Key {
        self.key.clone()
    }

    /// La copia de hoy del archivo como esta en el disco, si todavia no hay. Solo de uno que
    /// abre con esta clave: uno roto no ocupa el lugar de una copia buena.
    fn keep_copy(&self, path: &Path) -> Result<(), Error> {
        let to = copy_path(path, &chrono::Local::now().format("%Y-%m-%d").to_string());
        if to.exists() || !path.exists() {
            return Ok(());
        }
        let raw = std::fs::read(path)?;
        decrypt(serde_json::from_slice(&raw).map_err(|_| Error::Corrupt)?, self.key.clone())?;
        std::fs::create_dir_all(copies_dir(path))?;
        crate::disk::replace(&to, &raw)?;
        for day in copies(path).iter().skip(COPIES) {
            let _ = std::fs::remove_file(copy_path(path, day));
        }
        Ok(())
    }

    pub fn save(&self, path: &Path, data: &VaultData) -> Result<(), Error> {
        // Sin copia se guarda igual: perder el cambio seria peor.
        if let Err(e) = self.keep_copy(path) {
            log::warn!("no se pudo guardar la copia del vault: {e}");
        }
        let pt = Zeroizing::new(serde_json::to_vec(data).unwrap());
        let nonce = random::<12>();
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).unwrap();
        let ct = cipher
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: &pt, aad: &aad(&self.kdf) })
            .map_err(|_| Error::Corrupt)?;
        let f = File { v: 1, kdf: self.kdf.clone(), nonce: B64.encode(nonce), data: B64.encode(ct) };
        // Un corte de luz deja el vault de antes o el nuevo, nunca uno a medias.
        crate::disk::replace(path, &serde_json::to_vec_pretty(&f).unwrap())?;
        Ok(())
    }

    /// Cambia la contrasena maestra (sal nueva, misma data). Las copias de antes se borran (las
    /// abre la contrasena vieja) y queda una con la nueva.
    pub fn rekey(&mut self, path: &Path, password: &str, data: &VaultData) -> Result<(), Error> {
        let fresh = create(path, password, data.clone())?;
        *self = fresh;
        for day in copies(path) {
            if let Err(e) = std::fs::remove_file(copy_path(path, &day)) {
                log::warn!("no se pudo borrar una copia del vault con la contrasena vieja: {e}");
            }
        }
        if let Err(e) = self.keep_copy(path) {
            log::warn!("no se pudo guardar la copia del vault: {e}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_wrong_password() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let mut d = VaultData::default();
        d.denylist.push("shutdown".into());
        create(&p, "correct horse", d).unwrap();
        let (_, back) = open(&p, "correct horse").unwrap();
        assert_eq!(back.denylist, vec!["shutdown"]);
        assert!(matches!(open(&p, "wrong pass"), Err(Error::WrongPassword)));
        // El archivo no contiene nada en claro.
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("shutdown"));
    }

    fn with(rule: &str) -> VaultData {
        VaultData { denylist: vec![rule.into()], ..Default::default() }
    }

    /// Una copia por dia, de antes del primer cambio, y no mas de `COPIES`.
    #[test]
    fn keeps_a_copy_per_day() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let v = create(&p, "correct horse", with("uno")).unwrap();
        assert!(copies(&p).is_empty(), "al crearlo no habia nada que copiar");
        v.save(&p, &with("dos")).unwrap();
        v.save(&p, &with("tres")).unwrap();
        let today = copies(&p);
        assert_eq!(today.len(), 1);
        assert_eq!(open(&copy_path(&p, &today[0]), "correct horse").unwrap().1.denylist, vec!["uno"]);
        // Con dias de antes: quedan los mas nuevos.
        std::fs::remove_file(copy_path(&p, &today[0])).unwrap();
        for d in 1..=9 {
            std::fs::copy(&p, copy_path(&p, &format!("2020-01-0{d}"))).unwrap();
        }
        std::fs::write(copies_dir(&p).join("notas.txt"), "mio").unwrap();
        v.save(&p, &with("cuatro")).unwrap();
        let days = copies(&p);
        assert_eq!((days.len(), days[0].as_str(), days[COPIES - 1].as_str()), (COPIES, today[0].as_str(), "2020-01-04"));
        assert!(copies_dir(&p).join("notas.txt").exists());
    }

    #[test]
    fn a_damaged_vault_comes_back_from_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let v = create(&p, "correct horse", with("uno")).unwrap();
        v.save(&p, &with("dos")).unwrap();
        let day = copies(&p).remove(0);
        assert!(!damaged(&p));
        // Lo que deja un corte de luz: el largo justo, con ceros; o cortado al medio.
        let good = std::fs::read(&p).unwrap();
        for bad in [vec![0; good.len()], vec![0xFF; 40], good[..good.len() / 2].to_vec(), Vec::new()] {
            std::fs::write(&p, &bad).unwrap();
            assert!(damaged(&p));
            assert!(matches!(open(&p, "correct horse"), Err(Error::Corrupt)));
        }
        // Un vault roto no pisa la copia buena.
        std::fs::remove_file(copy_path(&p, &day)).unwrap();
        v.save(&p, &with("dos")).unwrap();
        assert!(copies(&p).is_empty());
        v.save(&p, &with("tres")).unwrap();
        std::fs::write(&p, "roto").unwrap();

        assert!(matches!(restore(&p, &day, "wrong pass"), Err(Error::WrongPassword)));
        assert_eq!(std::fs::read(&p).unwrap(), b"roto", "con otra contrasena no cambia nada");
        assert!(restore(&p, "../vault", "correct horse").is_err());
        let (_, d) = restore(&p, &day, "correct horse").unwrap();
        assert_eq!(d.denylist, vec!["dos"]);
        assert_eq!(open(&p, "correct horse").unwrap().1.denylist, vec!["dos"]);
        let kept = std::fs::read_dir(dir.path()).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("vault-replaced-")).unwrap();
        assert_eq!(std::fs::read(kept.path()).unwrap(), b"roto");
    }

    /// La contrasena vieja no puede seguir abriendo una copia despues de cambiarla.
    #[test]
    fn a_new_password_drops_the_old_copies() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let mut v = create(&p, "correct horse", with("uno")).unwrap();
        v.save(&p, &with("dos")).unwrap();
        std::fs::copy(&p, copy_path(&p, "2020-01-01")).unwrap();
        v.rekey(&p, "battery staple", &with("dos")).unwrap();
        let days = copies(&p);
        assert_eq!(days.len(), 1);
        assert!(matches!(open(&copy_path(&p, &days[0]), "correct horse"), Err(Error::WrongPassword)));
        assert_eq!(open(&copy_path(&p, &days[0]), "battery staple").unwrap().1.denylist, vec!["dos"]);
    }

    /// La clave que pasa una version a la siguiente al actualizar abre el mismo vault, y una
    /// cualquiera no.
    #[test]
    fn open_with_the_handed_key() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let mut d = VaultData::default();
        d.denylist.push("reboot".into());
        let v = create(&p, "correct horse", d).unwrap();
        let (again, back) = open_with_key(&p, v.key()).unwrap();
        assert_eq!(back.denylist, vec!["reboot"]);
        // Sigue pudiendo guardar con esa clave, y la contrasena sigue abriendo.
        again.save(&p, &back).unwrap();
        assert!(open(&p, "correct horse").is_ok());
        assert!(matches!(open_with_key(&p, Zeroizing::new([7u8; 32])), Err(Error::WrongPassword)));
    }
}
