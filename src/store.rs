use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

const SERVICE: &str = "brisa";
const OPENROUTER: &str = "openrouter";

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, OPENROUTER).map_err(key_error)
}

fn key_error(error: keyring::Error) -> String {
    format!("Error del Administrador de credenciales: {error}")
}

pub fn load_key() -> Result<Option<String>, String> {
    match entry()?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(key_error(error)),
    }
}

pub fn save_key(key: &str) -> Result<(), String> {
    entry()?.set_password(key).map_err(key_error)
}

pub fn delete_key() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(key_error(error)),
    }
}

/// Ajustes que sobreviven al cierre. Nunca contiene claves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub model: Option<String>,
    /// Motivo por el que OpenRouter está bloqueado, si lo está.
    pub lock: Option<String>,
}

fn state_path() -> io::Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .ok_or_else(|| io::Error::other("no existe la variable APPDATA"))?;
    Ok(PathBuf::from(base).join("brisa").join("state.json"))
}

/// Si el archivo existe pero no se puede leer, arranca bloqueado: podría
/// contener un bloqueo por coste.
pub fn load_state() -> State {
    let result = state_path().and_then(fs::read);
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
        model: None,
        lock: Some(format!("No se pudo leer el estado guardado ({error})")),
    }
}

pub fn save_state(state: &State) -> io::Result<()> {
    let path = state_path()?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(state)?)?;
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
}
