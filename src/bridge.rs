//! Modo puente: prepara preguntas para webs de IA y aplica sus respuestas.
//! El usuario pega y copia a mano; aquí no se automatiza ninguna web.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

const MAX_PROMPT_BYTES: usize = 300 * 1024;
const PROMPT_START: &str = "[Consulta preparada con Brisa]";
const FILE_START: &str = "=== ARCHIVO: ";
const FILE_END: &str = "=== FIN ===";
const INSTRUCTIONS: &str = "\
Si propones cambios en archivos, devuelve cada archivo modificado o nuevo COMPLETO, \
sin omitir partes, todos dentro de un único bloque de código y con este formato exacto:

=== ARCHIVO: ruta/relativa.ext ===
contenido completo del archivo
=== FIN ===

Si no hay cambios en archivos, responde con normalidad.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Site {
    #[default]
    DeepSeek,
    Qwen,
}

impl Site {
    pub const ALL: [Site; 2] = [Site::DeepSeek, Site::Qwen];

    pub fn name(self) -> &'static str {
        match self {
            Site::DeepSeek => "DeepSeek",
            Site::Qwen => "Qwen",
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Site::DeepSeek => "https://chat.deepseek.com/",
            Site::Qwen => "https://chat.qwen.ai/",
        }
    }

    /// Nombre con el que se cuentan sus envíos.
    pub fn usage_name(self) -> &'static str {
        match self {
            Site::DeepSeek => "deepseek-web",
            Site::Qwen => "qwen-web",
        }
    }

    pub fn other(self) -> Site {
        match self {
            Site::DeepSeek => Site::Qwen,
            Site::Qwen => Site::DeepSeek,
        }
    }
}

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

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Text(String),
    Changes(Vec<Change>),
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

/// Añade a la pregunta los archivos mencionados como `@ruta` o `@"ruta"`.
pub fn build_prompt(root: &Path, question: &str) -> Result<String, String> {
    let mut prompt = format!("{PROMPT_START}\n\n{question}\n\n{INSTRUCTIONS}\n");
    for name in mentions(question) {
        let path = resolve(root, &name)?;
        let content = fs::read_to_string(&path)
            .map_err(|error| format!("No se puede leer @{name} como texto: {error}"))?;
        prompt.push_str(&format!("\n{FILE_START}{name} ===\n{content}"));
        if !content.ends_with('\n') {
            prompt.push('\n');
        }
        prompt.push_str(FILE_END);
        prompt.push('\n');
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err("Los archivos ocupan demasiado (máximo 300 KB). Adjunta menos.".into());
        }
    }
    Ok(prompt)
}

fn mentions(question: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut previous = ' ';
    for (index, c) in question.char_indices() {
        if c == '@' && previous.is_whitespace() {
            let rest = &question[index + 1..];
            let name = match rest.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next(),
                None => rest
                    .split_whitespace()
                    .next()
                    .map(|name| name.trim_end_matches(['.', ',', ';', ':', '?', '!', ')'])),
            };
            let name = name.unwrap_or_default().to_owned();
            if !rest.starts_with(char::is_whitespace) && !name.is_empty() && !names.contains(&name)
            {
                names.push(name);
            }
        }
        previous = c;
    }
    names
}

/// Convierte una ruta relativa en absoluta y rechaza cualquiera que pueda
/// salir del proyecto o tocar la carpeta de Git.
fn resolve(root: &Path, name: &str) -> Result<PathBuf, String> {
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

pub fn read_reply(root: &Path, text: &str) -> Result<Reply, String> {
    let text = text.replace("\r\n", "\n");
    if text.trim().is_empty() {
        return Err("El portapapeles está vacío. Copia antes la respuesta.".into());
    }
    if text.starts_with(PROMPT_START) {
        return Err("Aún está copiada tu pregunta. Copia antes la respuesta de la IA.".into());
    }
    let files = parse_files(&text)?;
    if files.is_empty() {
        return Ok(Reply::Text(text));
    }
    let mut changes: Vec<Change> = Vec::new();
    for (name, content) in files {
        let path = resolve(root, &name)?;
        if changes.iter().any(|change| change.path == path) {
            return Err(format!("La respuesta incluye {name} dos veces."));
        }
        let old =
            read_current(&path).map_err(|error| format!("No se puede leer {name}: {error}"))?;
        let new = match &old {
            Some(old) => match_style(old, content),
            None => content,
        };
        if old.as_ref() != Some(&new) {
            changes.push(Change {
                name,
                path,
                old,
                new,
            });
        }
    }
    if changes.is_empty() {
        return Err("La respuesta no cambia nada: los archivos ya están así.".into());
    }
    Ok(Reply::Changes(changes))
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

fn parse_files(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(name) = line.trim().strip_prefix(FILE_START) else {
            continue;
        };
        let name = name.trim_end_matches('=').trim().to_owned();
        let mut content = Vec::new();
        loop {
            match lines.next() {
                Some(line) if line.trim() == FILE_END => break,
                Some(line) if line.trim().starts_with(FILE_START) => {
                    return Err(incomplete(&name));
                }
                Some(line) => content.push(line),
                None => return Err(incomplete(&name)),
            }
        }
        // Algunas IAs envuelven además cada archivo en su propio bloque.
        if content.len() >= 2 && content[0].starts_with("```") && content.last() == Some(&"```") {
            content.pop();
            content.remove(0);
        }
        let mut content = content.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        files.push((name, content));
    }
    Ok(files)
}

fn incomplete(name: &str) -> String {
    format!("La respuesta está cortada: falta el final de {name}. No se ha cambiado nada.")
}

/// Escribe los cambios aceptados. Antes comprueba que ningún archivo haya
/// cambiado desde que se mostraron.
pub fn apply(changes: &[Change]) -> Result<(), String> {
    for change in changes {
        let current = read_current(&change.path)
            .map_err(|error| format!("No se puede leer {}: {error}", change.name))?;
        if current != change.old {
            return Err(format!(
                "{} ha cambiado mientras lo revisabas. No se ha guardado nada; léelo de nuevo con Ctrl+L.",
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
mod tests {
    use super::*;

    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Self {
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

    fn changes(reply: Reply) -> Vec<Change> {
        match reply {
            Reply::Changes(changes) => changes,
            Reply::Text(text) => panic!("se esperaban cambios: {text}"),
        }
    }

    #[test]
    fn finds_mentions_but_not_emails() {
        assert_eq!(
            mentions("mira @src/a.rs, @\"mi nota.txt\" y a@b.com (@ no) @src/a.rs."),
            ["src/a.rs", "mi nota.txt"]
        );
    }

    #[test]
    fn prompt_includes_files_and_is_not_taken_as_a_reply() {
        let project = Project::new("prompt");
        fs::write(project.0.join("src/a.rs"), "fn a() {}").unwrap();
        let prompt = build_prompt(&project.0, "arregla @src/a.rs").unwrap();
        assert!(prompt.contains("=== ARCHIVO: src/a.rs ===\nfn a() {}\n=== FIN ==="));
        assert!(read_reply(&project.0, &prompt).is_err());
        assert!(build_prompt(&project.0, "mira @no-existe").is_err());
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
    fn reviews_and_applies_changes_keeping_line_endings() {
        let project = Project::new("aplicar");
        let file = project.0.join("src/a.rs");
        fs::write(&file, "uno\r\ndos").unwrap();
        let reply = "Claro:\n```\n=== ARCHIVO: src/a.rs ===\nuno\ntres\n=== FIN ===\n\
                     === ARCHIVO: nuevo/b.txt ===\n```txt\nhola\n```\n=== FIN ===\n```\n";
        let changes = changes(read_reply(&project.0, reply).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), "uno\r\ndos");
        apply(&changes).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "uno\r\ntres");
        let new = fs::read_to_string(project.0.join("nuevo/b.txt")).unwrap();
        assert_eq!(new, "hola\n");
    }

    #[test]
    fn does_not_overwrite_a_file_edited_meanwhile() {
        let project = Project::new("conflicto");
        let file = project.0.join("a.txt");
        fs::write(&file, "1\n").unwrap();
        let reply =
            "=== ARCHIVO: b.txt ===\nx\n=== FIN ===\n=== ARCHIVO: a.txt ===\n2\n=== FIN ===";
        let changes = changes(read_reply(&project.0, reply).unwrap());
        fs::write(&file, "editado\n").unwrap();
        assert!(apply(&changes).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "editado\n");
        assert!(!project.0.join("b.txt").exists());
    }

    #[test]
    fn rejects_cut_replies_and_accepts_plain_text() {
        let project = Project::new("cortada");
        let cut = read_reply(&project.0, "=== ARCHIVO: a.txt ===\nmedio");
        assert!(cut.unwrap_err().contains("cortada"));
        assert_eq!(
            read_reply(&project.0, "Hola\r\nadiós").unwrap(),
            Reply::Text("Hola\nadiós".into())
        );
        assert!(read_reply(&project.0, " \n").is_err());
    }
}
