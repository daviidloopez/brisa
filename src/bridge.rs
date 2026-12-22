//! Modo puente: prepara preguntas para webs de IA y aplica sus respuestas.
//! El usuario pega y copia a mano; aquí no se automatiza ninguna web.

use std::{fs, path::Path};

use crate::files::{self, Change};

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

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Text(String),
    Changes(Vec<Change>),
}

/// Añade a la pregunta los archivos mencionados como `@ruta` o `@"ruta"`.
pub fn build_prompt(root: &Path, question: &str) -> Result<String, String> {
    let mut prompt = format!("{PROMPT_START}\n\n{question}\n\n{INSTRUCTIONS}\n");
    for name in mentions(question) {
        let path = files::resolve(root, &name)?;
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
        let Some(change) = files::propose(root, &name, content)? else {
            continue;
        };
        if changes.iter().any(|other| other.is_same_file(&change)) {
            return Err(format!("La respuesta incluye {name} dos veces."));
        }
        changes.push(change);
    }
    if changes.is_empty() {
        return Err("La respuesta no cambia nada: los archivos ya están así.".into());
    }
    Ok(Reply::Changes(changes))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{apply, tests::Project};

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
