use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    chats::{Chat, Summary},
    provider::{Model, Provider},
    usage::History,
};

const SERVICE: &str = "brisa";

fn entry(provider: Provider) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, provider.key_name()).map_err(key_error)
}

fn key_error(error: keyring::Error) -> String {
    format!("Error del Administrador de credenciales: {error}")
}

pub fn load_key(provider: Provider) -> Result<Option<String>, String> {
    match entry(provider)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(key_error(error)),
    }
}

pub fn save_key(provider: Provider, key: &str) -> Result<(), String> {
    entry(provider)?.set_password(key).map_err(key_error)
}

pub fn delete_key(provider: Provider) -> Result<(), String> {
    match entry(provider)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(key_error(error)),
    }
}

/// Ajustes que sobreviven al cierre. Nunca contiene claves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub provider: Provider,
    pub model: Option<String>,
    /// Motivo por el que OpenRouter está bloqueado, si lo está.
    pub lock: Option<String>,
    /// Últimos modelos vistos en Codex, para no abrirlo solo por la lista.
    #[serde(default)]
    pub codex_models: Vec<Model>,
}

const STATE_FILE: &str = "state.json";
const USAGE_FILE: &str = "usage.json";

fn data_path(name: &str) -> io::Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .ok_or_else(|| io::Error::other("no existe la variable APPDATA"))?;
    Ok(PathBuf::from(base).join("brisa").join(name))
}

/// Si el archivo existe pero no se puede leer, arranca bloqueado: podría
/// contener un bloqueo por coste.
pub fn load_state() -> State {
    let result = data_path(STATE_FILE).and_then(fs::read);
    match result {
        Ok(bytes) => parse_state(&bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => State::default(),
        Err(error) => unreadable(&error),
    }
}

fn parse_state(bytes: &[u8]) -> State {
    serde_json::from_slice(bytes).unwrap_or_else(|error| unreadable(&error))
}

fn unreadable(error: &dyn std::fmt::Display) -> State {
    State {
        lock: Some(format!("No se pudo leer el estado guardado ({error})")),
        ..State::default()
    }
}

pub fn save_state(state: &State) -> io::Result<()> {
    write_json(STATE_FILE, state)
}

/// Es solo un recuento orientativo: si falta o está dañado, empieza de cero.
pub fn load_usage() -> History {
    data_path(USAGE_FILE)
        .and_then(fs::read)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_usage(history: &History) -> io::Result<()> {
    write_json(USAGE_FILE, history)
}

const CHATS_FOLDER: &str = "chats";

fn chat_file(id: &str) -> String {
    format!("{CHATS_FOLDER}/{id}.json")
}

pub fn save_chat(id: &str, chat: &Chat) -> io::Result<()> {
    write_json(&chat_file(id), chat)
}

pub fn load_chat(id: &str) -> io::Result<Chat> {
    let bytes = fs::read(data_path(&chat_file(id))?)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn delete_chat(id: &str) -> io::Result<()> {
    fs::remove_file(data_path(&chat_file(id))?)
}

/// Conversaciones guardadas, de la más reciente a la más antigua, y cuántos
/// archivos no se han podido leer.
pub fn list_chats() -> io::Result<(Vec<Summary>, usize)> {
    let entries = match fs::read_dir(data_path(CHATS_FOLDER)?) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((vec![], 0)),
        entries => entries?,
    };
    let mut chats = Vec::new();
    let mut damaged = 0;
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let id = path.file_stem().and_then(|stem| stem.to_str());
        let summary = fs::read(&path)
            .ok()
            .and_then(|bytes| Summary::parse(id?, &bytes));
        match summary {
            Some(summary) => chats.push(summary),
            None => damaged += 1,
        }
    }
    chats.sort_by_key(|chat| std::cmp::Reverse(chat.updated));
    Ok((chats, damaged))
}

fn write_json(name: &str, value: &impl Serialize) -> io::Result<()> {
    let path = data_path(name)?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_state_starts_locked() {
        assert!(parse_state(b"{ roto").lock.is_some());
        assert!(parse_state(b"{}").lock.is_none());
    }

    #[test]
    fn reads_the_state_saved_by_version_0_2() {
        let state = parse_state(br#"{"model":"a/b:free","lock":null}"#);
        assert_eq!(state.provider, Provider::OpenRouter);
        assert_eq!(state.model.as_deref(), Some("a/b:free"));
    }
}
