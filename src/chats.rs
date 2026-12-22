//! Conversaciones guardadas, una por archivo, con su carpeta de trabajo.

use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::IgnoredAny};

use crate::{
    provider::{Message, Role},
    tools,
};

const TITLE_LENGTH: usize = 60;

/// Mensaje de la conversación y, si algo fue mal, su aviso.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(flatten)]
    pub message: Message,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub title: String,
    pub folder: String,
    /// Segundos desde 1970.
    pub updated: u64,
    pub messages: Vec<Entry>,
}

impl Chat {
    /// Prepara la conversación para guardarla: sin respuestas vacías ni el
    /// contenido de archivos con posibles secretos.
    pub fn new(folder: String, entries: &[Entry]) -> Option<Self> {
        let mut secret_calls = HashSet::new();
        let mut messages = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut entry = entry.clone();
            let message = &mut entry.message;
            for call in &message.tool_calls {
                if tools::reads_secret(call) {
                    secret_calls.insert(call.id.clone());
                } else {
                    // Algunos proveedores repiten los identificadores.
                    secret_calls.remove(&call.id);
                }
            }
            if let Some(id) = &message.tool_call_id
                && secret_calls.contains(id)
            {
                message.content = "[Contenido no guardado: puede tener claves]".into();
            }
            let is_empty = message.content.is_empty() && message.tool_calls.is_empty();
            if !is_empty || message.role == Role::Tool {
                messages.push(entry);
            }
        }
        let question = messages.iter().find(|e| e.message.role == Role::User)?;
        Some(Self {
            title: title(&question.message.content),
            folder,
            updated: now(),
            messages,
        })
    }
}

fn title(question: &str) -> String {
    let line = question.lines().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or("Sin título").trim();
    let mut title: String = line.chars().take(TITLE_LENGTH).collect();
    if title.len() < line.len() {
        title.push('…');
    }
    title
}

/// Lo necesario para la lista, sin cargar los mensajes en memoria.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub updated: u64,
    pub messages: usize,
}

#[derive(Deserialize)]
struct Header {
    title: String,
    folder: String,
    updated: u64,
    messages: Vec<IgnoredAny>,
}

impl Summary {
    pub fn parse(id: &str, bytes: &[u8]) -> Option<Self> {
        let header: Header = serde_json::from_slice(bytes).ok()?;
        Some(Self {
            id: id.to_owned(),
            title: header.title,
            folder: header.folder,
            updated: header.updated,
            messages: header.messages.len(),
        })
    }

    pub fn age(&self) -> String {
        let minutes = now().saturating_sub(self.updated) / 60;
        match minutes {
            0 => "ahora mismo".into(),
            1..60 => format!("hace {minutes} min"),
            60..1440 => format!("hace {} h", minutes / 60),
            1440..2880 => "hace 1 día".into(),
            _ => format!("hace {} días", minutes / 1440),
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Identificador nuevo, que también sirve de nombre de archivo.
pub fn new_id() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis())
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ToolCall;

    fn entry(role: Role, content: &str) -> Entry {
        Entry {
            message: Message::new(role, content.into()),
            note: None,
        }
    }

    fn read(id: &str, path: &str, result: &str) -> [Entry; 2] {
        let arguments = serde_json::json!({ "path": path }).to_string();
        let mut call = entry(Role::Assistant, "");
        call.message.tool_calls = vec![ToolCall::new(id, "read_file", &arguments)];
        let mut answer = entry(Role::Tool, result);
        answer.message.tool_call_id = Some(id.into());
        [call, answer]
    }

    #[test]
    fn survives_a_round_trip_to_disk_format() {
        let mut entries = vec![entry(Role::User, "\nhola\nmás")];
        entries.extend(read("1", "a.txt", "contenido"));
        entries.push(entry(Role::Assistant, "adiós"));
        entries[3].note = Some("cortada".into());
        let chat = Chat::new(r"C:\x".into(), &entries).unwrap();
        assert_eq!((chat.title.as_str(), &chat.messages), ("hola", &entries));
        let bytes = serde_json::to_vec(&chat).unwrap();
        assert_eq!(serde_json::from_slice::<Chat>(&bytes).unwrap(), chat);
        let summary = Summary::parse("7", &bytes).unwrap();
        assert_eq!(
            (summary.messages, summary.age().as_str()),
            (4, "ahora mismo")
        );
        assert!(Summary::parse("7", b"{ roto").is_none());
    }

    #[test]
    fn secrets_are_never_saved() {
        let mut entries = vec![entry(Role::User, "hola")];
        entries.extend(read("call_0", ".env", "CLAVE=123"));
        // El mismo identificador, reutilizado para un archivo normal.
        entries.extend(read("call_0", "a.txt", "normal"));
        let chat = Chat::new(String::new(), &entries).unwrap();
        let text = serde_json::to_string(&chat).unwrap();
        assert!(!text.contains("CLAVE=123") && text.contains("normal"));
    }

    #[test]
    fn skips_empty_replies_and_empty_chats() {
        let entries = [entry(Role::User, "hola"), entry(Role::Assistant, "")];
        assert_eq!(
            Chat::new(String::new(), &entries).unwrap().messages.len(),
            1
        );
        assert!(Chat::new(String::new(), &[]).is_none());
        assert_eq!(title(&"ñ".repeat(80)).chars().count(), TITLE_LENGTH + 1);
    }
}
