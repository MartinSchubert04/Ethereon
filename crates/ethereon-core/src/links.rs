//! Enlaces simbolicos al copiar una carpeta entera. Se siguen, como `scp -r`: se copia lo que hay del
//! otro lado. Dos no se pueden seguir, y se dejan afuera sin cortar lo demas: el que no lleva a nada,
//! y el que vuelve a una carpeta que ya lo contiene (copiarlo no terminaria nunca).

use std::sync::Arc;

use crate::{Error, Result};

/// Las carpetas por las que se entro hasta aca, con su ruta sin enlaces.
#[derive(Clone, Default)]
pub(crate) struct Trail(Option<Arc<(String, Trail)>>);

impl Trail {
    /// Entra a `real`. `None` si ya se estaba adentro: es una vuelta.
    pub fn enter(&self, real: String) -> Option<Trail> {
        let mut at = &self.0;
        while let Some(t) = at {
            if t.0 == real {
                return None;
            }
            at = &t.1 .0;
        }
        Some(Trail(Some(Arc::new((real, self.clone())))))
    }

    /// La ruta de la carpeta donde se esta.
    pub fn here(&self) -> &str {
        self.0.as_ref().map_or("", |t| &t.0)
    }
}

/// Los enlaces que quedaron afuera.
#[derive(Debug, Default)]
#[must_use]
pub struct Left(pub(crate) Vec<String>);

impl Left {
    pub fn add(&mut self, path: impl Into<String>) {
        self.0.push(path.into());
    }

    /// Termino de copiar: si falto algo, se dice que (no es lo mismo que haber copiado todo).
    pub fn report(self) -> Result<()> {
        const SHOWN: usize = 5;
        if self.0.is_empty() {
            return Ok(());
        }
        let more = self.0.len().saturating_sub(SHOWN);
        let list = self.0.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
        Err(Error::Partial(format!(
            "everything was copied except links that lead nowhere or back to a folder they are in: {list}{}",
            if more > 0 { format!(" and {more} more") } else { String::new() }
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_not_entered_twice_on_the_same_way() {
        let a = Trail::default().enter("/a".into()).unwrap();
        let b = a.enter("/a/b".into()).unwrap();
        assert_eq!(b.here(), "/a/b");
        assert!(b.enter("/a".into()).is_none() && b.enter("/a/b".into()).is_none());
        // Por otro camino si: dos enlaces a la misma carpeta se copian los dos.
        assert!(a.enter("/c".into()).is_some() && b.enter("/c".into()).is_some());
    }

    #[test]
    fn what_was_left_out_is_told() {
        assert!(Left::default().report().is_ok());
        let e = Left((0..7).map(|i| format!("l{i}")).collect()).report().unwrap_err().to_string();
        assert!(e.contains("l0, l1, l2, l3, l4 and 2 more"), "{e}");
    }
}
