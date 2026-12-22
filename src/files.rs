//! Lectura y escritura de archivos, siempre dentro del proyecto.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

/// Cambio propuesto en un archivo del proyecto.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// Ruta relativa, tal como la escribió la IA.
    pub name: String,
    path: PathBuf,
    /// `None` si el archivo es nuevo.
    pub old: Option<String>,
    pub new: String,
}

#[cfg(test)]
impl Change {
    pub fn sample(name: &str, old: &str, new: &str) -> Self {
        Self {
            name: name.into(),
            path: name.into(),
            old: Some(old.into()),
            new: new.into(),
        }
    }
}

/// Convierte una ruta relativa en absoluta y rechaza cualquiera que pueda
/// salir del proyecto o tocar la carpeta de Git.
pub fn resolve(root: &Path, name: &str) -> Result<PathBuf, String> {
    let forbidden = || format!("Ruta no permitida: {name}");
    let mut path = root.to_path_buf();
    let mut parts = 0;
    for component in Path::new(name).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let part = part.to_str().ok_or_else(forbidden)?;
                // Windows ignora los puntos y espacios finales, y `git~1` es
                // el nombre corto de `.git`.
                let plain = part.trim_end_matches(['.', ' ']).to_lowercase();
                let is_git = plain == ".git" || plain.starts_with("git~");
                if plain.len() != part.len() || is_git || part.contains(':') {
                    return Err(forbidden());
                }
                path.push(part);
                parts += 1;
            }
            _ => return Err(forbidden()),
        }
    }
    if parts == 0 {
        return Err(forbidden());
    }
    // Un enlace dentro del proyecto podría apuntar fuera.
    let existing = path
        .ancestors()
        .find(|ancestor| ancestor.symlink_metadata().is_ok())
        .ok_or_else(forbidden)?;
    let real = existing.canonicalize().map_err(|_| forbidden())?;
    if !real.starts_with(root) {
        return Err(forbidden());
    }
    Ok(path)
}

/// Prepara un cambio sin escribir nada. Devuelve `None` si ya está así.
pub fn propose(root: &Path, name: &str, content: String) -> Result<Option<Change>, String> {
    let path = resolve(root, name)?;
    let old = read_current(&path).map_err(|error| format!("No se puede leer {name}: {error}"))?;
    let new = match &old {
        Some(old) => match_style(old, content),
        None => content,
    };
    if old.as_ref() == Some(&new) {
        return Ok(None);
    }
    Ok(Some(Change {
        name: name.to_owned(),
        path,
        old,
        new,
    }))
}

fn read_current(path: &Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Mantiene los finales de línea del archivo original.
fn match_style(old: &str, mut new: String) -> String {
    if !old.ends_with('\n') && new.ends_with('\n') {
        new.pop();
    }
    if old.contains("\r\n") {
        new = new.replace('\n', "\r\n");
    }
    new
}

/// Escribe los cambios aceptados. Antes comprueba que ningún archivo haya
/// cambiado desde que se mostraron.
pub fn apply(changes: &[Change]) -> Result<(), String> {
    for change in changes {
        let current = read_current(&change.path)
            .map_err(|error| format!("No se puede leer {}: {error}", change.name))?;
        if current != change.old {
            return Err(format!(
                "{} ha cambiado mientras lo revisabas. No se ha guardado nada; hay que leerlo de nuevo.",
                change.name
            ));
        }
    }
    for (done, change) in changes.iter().enumerate() {
        let parent = change.path.parent().unwrap_or(&change.path);
        fs::create_dir_all(parent)
            .and_then(|()| fs::write(&change.path, &change.new))
            .map_err(|error| {
                format!(
                    "Error al guardar {}: {error}. Archivos ya guardados: {done}.",
                    change.name
                )
            })?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Carpeta temporal que se borra al terminar la prueba.
    pub struct Project(pub PathBuf);

    impl Project {
        pub fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("brisa-{}-{name}", std::process::id()));
            fs::create_dir_all(root.join("src")).unwrap();
            Self(root.canonicalize().unwrap())
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn paths_cannot_leave_the_project() {
        let project = Project::new("rutas");
        for name in [
            "../fuera.txt",
            "src/../../fuera.txt",
            "/fuera.txt",
            "C:/fuera.txt",
            "C:fuera.txt",
            "\\\\servidor\\x",
            ".git/config",
            ".GIT/hooks/pre-commit",
            ".git./config",
            "git~1/config",
            "a.txt:oculto",
            ".",
            "",
        ] {
            assert!(resolve(&project.0, name).is_err(), "{name}");
        }
        assert!(resolve(&project.0, "./src/nueva/a.rs").is_ok());
        assert!(resolve(&project.0, ".gitignore").is_ok());
    }

    #[test]
    fn does_not_overwrite_a_file_edited_meanwhile() {
        let project = Project::new("conflicto");
        let file = project.0.join("a.txt");
        fs::write(&file, "1\n").unwrap();
        let change = propose(&project.0, "a.txt", "2\n".into()).unwrap().unwrap();
        fs::write(&file, "editado\n").unwrap();
        assert!(apply(&[change]).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "editado\n");
    }
}
