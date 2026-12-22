//! Comandos que se escriben en el chat empezando por `/`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Model,
    Agent,
    New,
    Retry,
    Chats,
    Usage,
    Settings,
    Unlock,
    Exit,
}

pub struct Info {
    pub action: Action,
    pub name: &'static str,
    /// Nombre en español, que también funciona.
    alias: &'static str,
    pub description: &'static str,
}

const fn info(
    action: Action,
    name: &'static str,
    alias: &'static str,
    description: &'static str,
) -> Info {
    Info {
        action,
        name,
        alias,
        description,
    }
}

pub const ALL: [Info; 9] = [
    info(
        Action::Model,
        "/model",
        "/modelo",
        "Elegir la IA y el modelo que responde",
    ),
    info(
        Action::Agent,
        "/agent",
        "/agente",
        "Activar o quitar el agente, que trabaja en tus archivos",
    ),
    info(
        Action::New,
        "/new",
        "/nuevo",
        "Empezar una charla nueva en esta carpeta",
    ),
    info(
        Action::Retry,
        "/retry",
        "/reintentar",
        "Repetir la pregunta con otro modelo gratuito",
    ),
    info(
        Action::Chats,
        "/chats",
        "/charlas",
        "Ver y abrir las charlas guardadas",
    ),
    info(
        Action::Usage,
        "/usage",
        "/usos",
        "Ver cuánto llevas gastado de cada IA",
    ),
    info(
        Action::Settings,
        "/settings",
        "/ajustes",
        "Añadir o borrar las claves de las IAs",
    ),
    info(
        Action::Unlock,
        "/unlock",
        "/desbloquear",
        "Desbloquear OpenRouter tras revisar un coste",
    ),
    info(
        Action::Exit,
        "/exit",
        "/salir",
        "Guardar la charla y salir de Brisa",
    ),
];

/// Una sola palabra que empieza por `/`. Una ruta como `/a/b` no cuenta.
pub fn is_command(text: &str) -> bool {
    text.strip_prefix('/')
        .is_some_and(|rest| !rest.contains(|c: char| c == '/' || c.is_whitespace()))
}

/// Comandos que encajan con lo escrito hasta ahora.
pub fn matching(text: &str) -> Vec<&'static Info> {
    if !is_command(text) {
        return vec![];
    }
    let text = text.to_lowercase();
    ALL.iter()
        .filter(|info| info.name.starts_with(&text) || info.alias.starts_with(&text))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_by_name_or_alias() {
        let names = |text| matching(text).iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(names("/").len(), ALL.len());
        assert_eq!(names("/mod"), ["/model"]);
        assert_eq!(names("/SALIR"), ["/exit"]);
        assert!(names("/nada").is_empty());
    }

    #[test]
    fn normal_messages_are_not_commands() {
        for text in [
            "hola",
            "",
            "/model por favor",
            "/usr/bin",
            "a /model",
            "/x\ny",
        ] {
            assert!(!is_command(text), "{text}");
        }
    }
}
