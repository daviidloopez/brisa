use std::time::Instant;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::{
    bridge::{Change, Reply, Site},
    editor::Editor,
    provider::{Failure, KeyInfo, Limits, Message, Model, Provider, Role, StreamEvent},
    store::State,
    usage::{self, Count, History},
};

const PREFERRED_MODEL: &str = "z-ai/glm-5.3:free";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Chat,
    Usage,
    Settings,
    Bridge,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Chat, Tab::Usage, Tab::Settings, Tab::Bridge];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Chat => "Chat",
            Tab::Usage => "Usos",
            Tab::Settings => "Ajustes",
            Tab::Bridge => "Puente",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    fn next(self) -> Tab {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn previous(self) -> Tab {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

pub enum KeyStatus {
    Checking,
    Missing,
    Valid(KeyInfo),
    /// Hay una clave guardada, pero no se ha podido comprobar.
    Problem(String),
}

pub enum Msg {
    Input(Event),
    /// Carácter de control que forma parte de un texto pegado.
    Pasted(char),
    Models(Provider, Result<Vec<Model>, String>),
    Key(Provider, KeyStatus),
    KeySaved(Provider, Result<KeyInfo, String>),
    KeyDeleted(Provider, Result<(), String>),
    Stream {
        id: u64,
        provider: Provider,
        event: StreamEvent,
    },
    BridgeSent(Site, Result<(), String>),
    BridgeReply(Result<Reply, String>),
    BridgeApplied(Result<usize, String>),
}

/// Trabajo que la aplicación pide hacer fuera de la interfaz.
#[derive(Debug, PartialEq)]
pub enum Command {
    LoadModels(Provider),
    CheckKey(Provider),
    SaveKey(Provider, String),
    DeleteKey(Provider),
    Send {
        id: u64,
        provider: Provider,
        model: String,
        messages: Vec<Message>,
    },
    Cancel,
    SaveState(State),
    SaveUsage,
    BridgeSend(Site, String),
    BridgeRead,
    BridgeApply(Vec<Change>),
}

/// Pestaña del modo puente.
#[derive(Default)]
pub struct Bridge {
    pub site: Site,
    pub input: Editor,
    pub reply: Option<Reply>,
    pub scroll: usize,
}

pub struct Entry {
    pub message: Message,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Waiting,
    Thinking,
    Writing,
}

pub struct App {
    pub tab: Tab,
    pub should_quit: bool,
    pub state: State,
    pub models: Vec<Model>,
    pub picker: Option<usize>,
    /// Estado de cada clave, en el orden de `Provider::ALL`.
    pub keys: [KeyStatus; Provider::ALL.len()],
    /// Proveedor elegido en la pestaña de ajustes.
    pub settings_provider: Provider,
    pub key_input: Editor,
    pub input: Editor,
    pub entries: Vec<Entry>,
    pub activity: Activity,
    pub sent_at: Option<Instant>,
    pub notice: Option<String>,
    /// Líneas desplazadas hacia arriba desde el final del chat.
    pub scroll: usize,
    pub bridge: Bridge,
    /// Carpeta del proyecto, para mostrarla.
    pub project: String,
    pub history: History,
    pub groq_limits: Option<Limits>,
    /// Modelo que se ofrece cuando el actual no puede responder.
    suggestion: Option<(Provider, String)>,
    /// Modelos que han fallado desde la última respuesta completa.
    failed: Vec<(Provider, String)>,
    request: u64,
    /// Último gasto acumulado que comunicó OpenRouter para esta clave.
    known_usage: Option<f64>,
}

impl App {
    pub fn new(state: State, history: History) -> Self {
        Self {
            tab: Tab::Chat,
            should_quit: false,
            state,
            models: Vec::new(),
            picker: None,
            keys: [const { KeyStatus::Checking }; Provider::ALL.len()],
            settings_provider: Provider::default(),
            key_input: Editor::default(),
            input: Editor::default(),
            entries: Vec::new(),
            activity: Activity::Idle,
            sent_at: None,
            notice: None,
            scroll: 0,
            bridge: Bridge::default(),
            project: String::new(),
            history,
            groq_limits: None,
            suggestion: None,
            failed: Vec::new(),
            request: 0,
            known_usage: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.activity != Activity::Idle
    }

    pub fn key(&self, provider: Provider) -> &KeyStatus {
        &self.keys[provider.index()]
    }

    fn has_key(&self, provider: Provider) -> bool {
        !matches!(self.key(provider), KeyStatus::Missing)
    }

    /// Modelos de los proveedores que tienen clave.
    pub fn available_models(&self) -> impl Iterator<Item = &Model> {
        self.models.iter().filter(|m| self.has_key(m.provider))
    }

    pub fn handle(&mut self, msg: Msg) -> Vec<Command> {
        match msg {
            // Windows también avisa al soltar la tecla; eso se ignora.
            Msg::Input(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                self.handle_key(&key)
            }
            Msg::Input(_) => vec![],
            Msg::Pasted(c) => {
                match self.tab {
                    Tab::Chat if self.picker.is_none() => self.input.insert(c),
                    Tab::Bridge if self.bridge.reply.is_none() => self.bridge.input.insert(c),
                    _ => {}
                }
                vec![]
            }
            Msg::Models(provider, result) => self.models_loaded(provider, result),
            Msg::Key(provider, status) => self.key_checked(provider, status),
            Msg::KeySaved(provider, Ok(info)) => {
                if provider == Provider::OpenRouter {
                    self.known_usage = Some(info.usage);
                }
                self.keys[provider.index()] = KeyStatus::Valid(info);
                self.notice = Some(format!(
                    "Clave de {} comprobada y guardada en Windows.",
                    provider.name()
                ));
                vec![Command::LoadModels(provider)]
            }
            Msg::KeySaved(provider, Err(error)) => {
                self.notice = Some(format!("La clave no se ha guardado. {error}"));
                vec![Command::CheckKey(provider)]
            }
            Msg::KeyDeleted(provider, Ok(())) => {
                self.keys[provider.index()] = KeyStatus::Missing;
                if provider == Provider::OpenRouter {
                    self.known_usage = None;
                }
                self.notice = Some(format!(
                    "Clave de {} borrada de este equipo.",
                    provider.name()
                ));
                vec![]
            }
            Msg::KeyDeleted(_, Err(error)) => {
                self.notice = Some(error);
                vec![]
            }
            Msg::Stream {
                id,
                provider,
                event,
            } => self.handle_stream(id, provider, event),
            Msg::BridgeSent(site, Ok(())) => {
                self.notice = Some(format!(
                    "Copiado. Pega en {} con Ctrl+V, copia su respuesta y vuelve para pulsar Ctrl+L.",
                    site.name()
                ));
                vec![self.count(site.usage_name(), 1, 0)]
            }
            Msg::BridgeReply(Ok(reply)) => {
                self.notice = None;
                self.bridge.scroll = 0;
                self.bridge.reply = Some(reply);
                vec![]
            }
            Msg::BridgeApplied(Ok(files)) => {
                self.bridge.input.take();
                self.notice = Some(format!("Archivos guardados: {files}."));
                vec![]
            }
            Msg::BridgeSent(_, Err(error))
            | Msg::BridgeReply(Err(error))
            | Msg::BridgeApplied(Err(error)) => {
                self.notice = Some(error);
                vec![]
            }
        }
    }

    fn handle_key(&mut self, key: &KeyEvent) -> Vec<Command> {
        // AltGr llega como Ctrl+Alt: en ese caso es texto (@, #, €...).
        let control = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if control && matches!(key.code, KeyCode::Char('c')) {
            self.should_quit = true;
            return vec![];
        }
        if self.picker.is_some() {
            return self.handle_picker_key(key.code);
        }
        match key.code {
            KeyCode::Tab => self.tab = self.tab.next(),
            KeyCode::BackTab => self.tab = self.tab.previous(),
            KeyCode::F(number @ 1..=4) => self.tab = Tab::ALL[usize::from(number) - 1],
            _ => {
                return match self.tab {
                    Tab::Chat => self.handle_chat_key(key.code, control),
                    Tab::Usage => self.handle_usage_key(key.code),
                    Tab::Settings => self.handle_settings_key(key.code, control),
                    Tab::Bridge => self.handle_bridge_key(key.code, control),
                };
            }
        }
        self.notice = None;
        vec![]
    }

    fn handle_chat_key(&mut self, code: KeyCode, control: bool) -> Vec<Command> {
        match code {
            KeyCode::Char('o') if control => return self.open_picker(),
            KeyCode::Char('n') if control => return self.new_conversation(),
            KeyCode::Char('r') if control => return self.use_suggestion(),
            KeyCode::Esc if self.is_busy() => return self.cancel(),
            KeyCode::Enter => return self.send(),
            KeyCode::Up => self.scroll += 1,
            KeyCode::Down => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            _ => edit(&mut self.input, code, control),
        }
        vec![]
    }

    fn handle_usage_key(&mut self, code: KeyCode) -> Vec<Command> {
        match code {
            KeyCode::Char('r') => Provider::ALL.map(Command::CheckKey).into(),
            _ => vec![],
        }
    }

    fn handle_settings_key(&mut self, code: KeyCode, control: bool) -> Vec<Command> {
        let provider = self.settings_provider;
        let last = Provider::ALL.len() - 1;
        match code {
            KeyCode::Up | KeyCode::Down => {
                let index = match code {
                    KeyCode::Up => provider.index().saturating_sub(1),
                    _ => (provider.index() + 1).min(last),
                };
                // Evita guardar por error la clave de uno en otro.
                self.key_input.take();
                self.settings_provider = Provider::ALL[index];
            }
            KeyCode::Enter => {
                let key = self.key_input.take().trim().to_owned();
                if key.is_empty() {
                    return vec![];
                }
                self.notice = Some("Comprobando la clave…".into());
                return vec![Command::SaveKey(provider, key)];
            }
            KeyCode::Char('d') if control => return vec![Command::DeleteKey(provider)],
            KeyCode::Char('u') if control && self.state.lock.is_some() => {
                self.state.lock = None;
                self.notice = Some("OpenRouter desbloqueado.".into());
                return vec![self.save_state()];
            }
            _ => edit(&mut self.key_input, code, control),
        }
        vec![]
    }

    fn handle_bridge_key(&mut self, code: KeyCode, control: bool) -> Vec<Command> {
        let bridge = &mut self.bridge;
        if control && code == KeyCode::Char('l') {
            return vec![Command::BridgeRead];
        }
        if bridge.reply.is_some() {
            match code {
                KeyCode::Up => bridge.scroll = bridge.scroll.saturating_sub(1),
                KeyCode::Down => bridge.scroll += 1,
                KeyCode::PageUp => bridge.scroll = bridge.scroll.saturating_sub(10),
                KeyCode::PageDown => bridge.scroll += 10,
                KeyCode::Esc => bridge.reply = None,
                KeyCode::Enter => {
                    if let Some(Reply::Changes(changes)) = bridge.reply.take() {
                        return vec![Command::BridgeApply(changes)];
                    }
                }
                _ => {}
            }
            return vec![];
        }
        match code {
            KeyCode::Char('o') if control => bridge.site = bridge.site.other(),
            KeyCode::Enter => {
                let question = bridge.input.text().trim();
                if !question.is_empty() {
                    return vec![Command::BridgeSend(bridge.site, question.to_owned())];
                }
            }
            _ => edit(&mut bridge.input, code, control),
        }
        vec![]
    }

    fn open_picker(&mut self) -> Vec<Command> {
        if self.is_busy() {
            return vec![];
        }
        if self.available_models().next().is_none() {
            let pending: Vec<_> = Provider::ALL
                .into_iter()
                .filter(|provider| self.has_key(*provider))
                .map(Command::LoadModels)
                .collect();
            self.notice = Some(if pending.is_empty() {
                "Añade una clave en Ajustes (F3) para ver modelos.".into()
            } else {
                "Cargando modelos gratuitos…".into()
            });
            return pending;
        }
        let current = self.available_models().position(|model| {
            model.provider == self.state.provider && Some(&model.id) == self.state.model.as_ref()
        });
        self.picker = Some(current.unwrap_or(0));
        vec![]
    }

    fn handle_picker_key(&mut self, code: KeyCode) -> Vec<Command> {
        let Some(index) = self.picker else {
            return vec![];
        };
        match code {
            KeyCode::Up => self.picker = Some(index.saturating_sub(1)),
            KeyCode::Down => {
                let last = self.available_models().count().saturating_sub(1);
                self.picker = Some((index + 1).min(last));
            }
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => {
                self.picker = None;
                let chosen = self.available_models().nth(index);
                if let Some((provider, id)) = chosen.map(|m| (m.provider, m.id.clone())) {
                    return vec![self.select(provider, id)];
                }
            }
            _ => {}
        }
        vec![]
    }

    fn select(&mut self, provider: Provider, model: String) -> Command {
        self.state.provider = provider;
        self.state.model = Some(model);
        self.save_state()
    }

    fn use_suggestion(&mut self) -> Vec<Command> {
        if self.is_busy() {
            return vec![];
        }
        let Some((provider, model)) = self.suggestion.take() else {
            return vec![];
        };
        let mut commands = vec![self.select(provider, model)];
        commands.extend(self.send());
        commands
    }

    fn new_conversation(&mut self) -> Vec<Command> {
        let commands = if self.is_busy() {
            self.cancel()
        } else {
            vec![]
        };
        self.entries.clear();
        self.scroll = 0;
        self.notice = None;
        commands
    }

    fn send(&mut self) -> Vec<Command> {
        if self.is_busy() || self.input.text().trim().is_empty() {
            return vec![];
        }
        let provider = self.state.provider;
        if self.is_locked(provider) {
            self.notice = Some("OpenRouter está bloqueado. Revisa Ajustes (F3).".into());
            return vec![];
        }
        if !self.has_key(provider) {
            self.notice = Some(missing_key(provider));
            return vec![];
        }
        let Some(model) = self.state.model.clone() else {
            self.notice = Some("Elige un modelo con Ctrl+O.".into());
            return vec![];
        };
        self.push(Role::User, self.input.text().trim().to_owned());
        self.input.take();
        let messages = self
            .entries
            .iter()
            .map(|entry| entry.message.clone())
            .collect();
        self.push(Role::Assistant, String::new());
        self.request += 1;
        self.activity = Activity::Waiting;
        self.sent_at = Some(Instant::now());
        self.notice = None;
        self.suggestion = None;
        self.scroll = 0;
        vec![Command::Send {
            id: self.request,
            provider,
            model,
            messages,
        }]
    }

    fn push(&mut self, role: Role, content: String) {
        self.entries.push(Entry {
            message: Message { role, content },
            note: None,
        });
    }

    fn cancel(&mut self) -> Vec<Command> {
        // Lo que aún llegue de esta petición se descartará por su número.
        self.request += 1;
        self.finish_with_failure(Failure {
            message: "Respuesta detenida.".into(),
            try_another: true,
        });
        let mut commands = vec![Command::Cancel];
        commands.extend(refresh_key(self.state.provider));
        commands
    }

    fn is_locked(&self, provider: Provider) -> bool {
        provider == Provider::OpenRouter && self.state.lock.is_some()
    }

    fn count(&mut self, service: &str, requests: u64, tokens: u64) -> Command {
        let count = Count { requests, tokens };
        self.history.add(service, usage::today(), count);
        Command::SaveUsage
    }

    fn handle_stream(&mut self, id: u64, provider: Provider, event: StreamEvent) -> Vec<Command> {
        match &event {
            StreamEvent::Accepted => return vec![self.count(provider.key_name(), 1, 0)],
            StreamEvent::Limits(limits) => {
                self.groq_limits = Some(limits.clone());
                return vec![];
            }
            _ => {}
        }
        // El coste se vigila siempre, aunque la petición ya se haya detenido.
        if let StreamEvent::Usage(usage) = &event {
            let mut commands = vec![self.count(provider.key_name(), 0, usage.total_tokens)];
            if provider == Provider::OpenRouter {
                if usage.charged() > 0.0 {
                    commands.extend(self.lock(format!(
                        "Una respuesta ha indicado un coste de ${}",
                        usage.charged()
                    )));
                } else if usage.cost.is_none() {
                    self.notice = Some("OpenRouter no ha confirmado el coste.".into());
                }
            }
            return commands;
        }
        if id != self.request {
            return vec![];
        }
        match event {
            StreamEvent::Thinking => {
                if self.activity == Activity::Waiting {
                    self.activity = Activity::Thinking;
                }
                vec![]
            }
            StreamEvent::Text(text) => {
                self.activity = Activity::Writing;
                if let Some(entry) = self.entries.last_mut() {
                    entry.message.content.push_str(&text);
                }
                vec![]
            }
            StreamEvent::Done { truncated } => {
                let empty = self
                    .entries
                    .last()
                    .is_some_and(|entry| entry.message.content.is_empty());
                if empty {
                    self.finish_with_error("El modelo no ha devuelto texto.".into());
                } else {
                    self.activity = Activity::Idle;
                    self.failed.clear();
                    if truncated && let Some(entry) = self.entries.last_mut() {
                        entry.note = Some("Respuesta cortada por el límite del modelo.".into());
                    }
                }
                refresh_key(provider)
            }
            StreamEvent::Failed(failure) => {
                self.finish_with_failure(failure);
                refresh_key(provider)
            }
            StreamEvent::Accepted | StreamEvent::Limits(_) | StreamEvent::Usage(_) => {
                unreachable!("tratado arriba")
            }
        }
    }

    /// Si otro modelo gratuito puede responder, lo propone; nunca cambia solo.
    fn finish_with_failure(&mut self, failure: Failure) {
        let mut message = failure.message;
        let unanswered = self
            .entries
            .last()
            .is_some_and(|entry| entry.message.content.is_empty());
        if failure.try_another && unanswered {
            if let Some(model) = self.state.model.clone() {
                self.failed.push((self.state.provider, model));
            }
            if let Some((provider, id, name)) = self.alternative() {
                message = format!("{message} Ctrl+R: probar con {name} ({}).", provider.name());
                self.suggestion = Some((provider, id));
            }
        }
        self.finish_with_error(message);
    }

    /// Prefiere otro proveedor, porque los límites suelen ser por cuenta.
    fn alternative(&self) -> Option<(Provider, String, String)> {
        let usable = |model: &&Model| {
            !self.is_locked(model.provider)
                && !self
                    .failed
                    .iter()
                    .any(|(provider, id)| *provider == model.provider && *id == model.id)
        };
        let model = self
            .available_models()
            .filter(usable)
            .min_by_key(|model| model.provider == self.state.provider)?;
        Some((model.provider, model.id.clone(), model.name.clone()))
    }

    /// Conserva lo ya escrito. Si no llegó nada, devuelve la pregunta a la
    /// caja de texto para poder reintentarla.
    fn finish_with_error(&mut self, error: String) {
        self.activity = Activity::Idle;
        match self.entries.last_mut() {
            Some(entry) if !entry.message.content.is_empty() => entry.note = Some(error),
            _ => {
                self.entries.pop();
                if let Some(question) = self.entries.pop()
                    && self.input.text().is_empty()
                {
                    self.input.set(question.message.content);
                }
                self.notice = Some(error);
            }
        }
    }

    fn lock(&mut self, reason: String) -> Vec<Command> {
        self.notice = Some(format!("OpenRouter bloqueado: {reason}."));
        self.state.lock = Some(reason);
        vec![self.save_state()]
    }

    fn save_state(&self) -> Command {
        Command::SaveState(self.state.clone())
    }

    fn models_loaded(
        &mut self,
        provider: Provider,
        result: Result<Vec<Model>, String>,
    ) -> Vec<Command> {
        let models = match result {
            Ok(models) => models,
            Err(error) => {
                self.notice = Some(error);
                return vec![];
            }
        };
        self.picker = None;
        let default = models
            .iter()
            .find(|model| model.id == PREFERRED_MODEL)
            .or(models.first())
            .map(|model| model.id.clone());
        let selected = self.state.model.clone();
        let still_there = models.iter().any(|m| Some(&m.id) == selected.as_ref());
        self.models.retain(|model| model.provider != provider);
        self.models.extend(models);
        self.models.sort_by_key(|model| model.provider);

        let is_current = self.state.provider == provider;
        // Sin modelo, o con uno cuya clave falta, se adopta el recién llegado.
        let needs_one = selected.is_none() || !self.has_key(self.state.provider);
        if (is_current && still_there) || (!is_current && !needs_one) {
            return vec![];
        }
        if let Some(old) = selected.filter(|_| is_current) {
            self.notice = Some(format!(
                "{old} ya no está disponible gratis. Revisa el modelo (Ctrl+O)."
            ));
        }
        self.state.provider = provider;
        self.state.model = default;
        vec![self.save_state()]
    }

    fn key_checked(&mut self, provider: Provider, status: KeyStatus) -> Vec<Command> {
        let usage = match &status {
            KeyStatus::Valid(info) => Some(info.usage),
            _ => None,
        };
        self.keys[provider.index()] = status;
        let Some(usage) = usage else { return vec![] };
        let mut commands = vec![];
        if !self.models.iter().any(|model| model.provider == provider) {
            commands.push(Command::LoadModels(provider));
        }
        if provider == Provider::OpenRouter {
            let previous = self.known_usage.replace(usage);
            if previous.is_some_and(|previous| usage > previous) {
                commands.extend(self.lock(format!("El gasto de la clave ha subido a ${usage}")));
            }
        }
        commands
    }
}

pub fn missing_key(provider: Provider) -> String {
    format!(
        "Falta la clave de {}. Añádela en Ajustes (F3).",
        provider.name()
    )
}

/// Solo OpenRouter informa del uso y del gasto al consultar la clave.
fn refresh_key(provider: Provider) -> Vec<Command> {
    match provider {
        Provider::OpenRouter => vec![Command::CheckKey(provider)],
        _ => vec![],
    }
}

fn edit(editor: &mut Editor, code: KeyCode, control: bool) {
    match code {
        KeyCode::Char(c) if !control => editor.insert(c),
        KeyCode::Backspace => editor.backspace(),
        KeyCode::Delete => editor.delete(),
        KeyCode::Left => editor.left(),
        KeyCode::Right => editor.right(),
        KeyCode::Home => editor.home(),
        KeyCode::End => editor.end(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OPEN: Provider = Provider::OpenRouter;

    fn model(provider: Provider, id: &str) -> Model {
        Model {
            provider,
            id: id.into(),
            name: id.into(),
            context: None,
        }
    }

    fn ready() -> App {
        let mut app = App::new(State::default(), History::default());
        app.handle(Msg::Key(Provider::Nvidia, KeyStatus::Missing));
        app.handle(Msg::Key(Provider::Groq, KeyStatus::Missing));
        app.handle(Msg::Key(OPEN, KeyStatus::Valid(KeyInfo::default())));
        let models = vec![model(OPEN, "a/b:free"), model(OPEN, "c/d:free")];
        app.handle(Msg::Models(OPEN, Ok(models)));
        app
    }

    fn add_groq(app: &mut App) {
        let saved = app.handle(Msg::KeySaved(Provider::Groq, Ok(KeyInfo::default())));
        assert_eq!(saved, [Command::LoadModels(Provider::Groq)]);
        let models = vec![model(Provider::Groq, "g/1")];
        app.handle(Msg::Models(Provider::Groq, Ok(models)));
    }

    fn busy(app: &mut App, id: u64) -> Vec<Command> {
        let failure = Failure {
            message: "[429]".into(),
            try_another: true,
        };
        stream(app, id, StreamEvent::Failed(failure))
    }

    fn press(app: &mut App, code: KeyCode) -> Vec<Command> {
        press_with(app, code, KeyModifiers::NONE)
    }

    fn press_with(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Vec<Command> {
        app.handle(Msg::Input(Event::Key(KeyEvent::new(code, modifiers))))
    }

    fn write(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn ask(app: &mut App) -> u64 {
        write(app, "hola");
        match press(app, KeyCode::Enter).pop() {
            Some(Command::Send { id, .. }) => id,
            other => panic!("se esperaba un envío: {other:?}"),
        }
    }

    fn stream(app: &mut App, id: u64, event: StreamEvent) -> Vec<Command> {
        app.handle(Msg::Stream {
            id,
            provider: OPEN,
            event,
        })
    }

    fn usage(cost: f64) -> StreamEvent {
        StreamEvent::Usage(serde_json::from_value(json!({"cost": cost})).unwrap())
    }

    #[test]
    fn tabs_wrap_and_function_keys_select() {
        let mut app = ready();
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.tab, Tab::Bridge);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.tab, Tab::Chat);
        press(&mut app, KeyCode::F(2));
        assert_eq!(app.tab, Tab::Usage);
    }

    #[test]
    fn ignores_key_release() {
        let mut app = ready();
        let mut key = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        key.kind = KeyEventKind::Release;
        app.handle(Msg::Input(Event::Key(key)));
        assert_eq!(app.tab, Tab::Chat);
    }

    #[test]
    fn letters_are_text_and_only_ctrl_c_quits() {
        let mut app = ready();
        write(&mut app, "qc1");
        press_with(
            &mut app,
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        assert_eq!(app.input.text(), "qc1@");
        assert!(!app.should_quit);
        press_with(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.should_quit);
    }

    #[test]
    fn pasted_newlines_do_not_send() {
        let mut app = ready();
        write(&mut app, "a");
        assert!(app.handle(Msg::Pasted('\n')).is_empty());
        write(&mut app, "b");
        assert_eq!(app.input.text(), "a\nb");
    }

    #[test]
    fn conversation_keeps_history() {
        let mut app = ready();
        let id = ask(&mut app);
        stream(&mut app, id, StreamEvent::Text("bue".into()));
        stream(&mut app, id, StreamEvent::Text("nas".into()));
        assert!(app.is_busy());
        let commands = stream(&mut app, id, StreamEvent::Done { truncated: false });
        assert_eq!(commands, [Command::CheckKey(OPEN)]);

        write(&mut app, "más");
        let Some(Command::Send { messages, .. }) = press(&mut app, KeyCode::Enter).pop() else {
            panic!("se esperaba un envío");
        };
        let texts: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(texts, ["hola", "buenas", "más"]);
    }

    #[test]
    fn failure_without_text_returns_the_question() {
        let mut app = ready();
        let id = ask(&mut app);
        stream(
            &mut app,
            id,
            StreamEvent::Failed(String::from("[429]").into()),
        );
        assert!(app.entries.is_empty() && !app.is_busy());
        assert_eq!(app.input.text(), "hola");
        assert_eq!(app.notice.as_deref(), Some("[429]"));
    }

    #[test]
    fn cancel_ignores_late_text_but_not_late_costs() {
        let mut app = ready();
        let id = ask(&mut app);
        stream(&mut app, id, StreamEvent::Text("a".into()));
        assert!(press(&mut app, KeyCode::Esc).contains(&Command::Cancel));
        stream(&mut app, id, StreamEvent::Text("b".into()));
        assert_eq!(app.entries[1].message.content, "a");
        stream(&mut app, id, usage(0.01));
        assert!(app.state.lock.is_some());
    }

    #[test]
    fn any_cost_locks_until_unlocked_by_hand() {
        let mut app = ready();
        let id = ask(&mut app);
        stream(&mut app, id, StreamEvent::Text("a".into()));
        let commands = stream(&mut app, id, usage(0.000001));
        assert!(commands.contains(&Command::SaveState(app.state.clone())));
        stream(&mut app, id, StreamEvent::Done { truncated: false });

        write(&mut app, "otra");
        assert!(press(&mut app, KeyCode::Enter).is_empty());
        press(&mut app, KeyCode::F(3));
        press_with(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(app.state.lock.is_none());
    }

    #[test]
    fn zero_cost_does_not_lock() {
        let mut app = ready();
        let id = ask(&mut app);
        assert_eq!(stream(&mut app, id, usage(0.0)), [Command::SaveUsage]);
        assert!(app.state.lock.is_none());
    }

    #[test]
    fn rising_key_spend_locks() {
        let mut app = ready();
        let info = KeyInfo {
            usage: 0.5,
            ..KeyInfo::default()
        };
        app.handle(Msg::Key(OPEN, KeyStatus::Valid(info)));
        assert!(app.state.lock.is_some());
    }

    #[test]
    fn missing_key_blocks_sending() {
        let mut app = ready();
        app.handle(Msg::Key(OPEN, KeyStatus::Missing));
        write(&mut app, "hola");
        assert!(press(&mut app, KeyCode::Enter).is_empty());
        assert_eq!(app.input.text(), "hola");
    }

    #[test]
    fn model_that_stops_being_free_is_replaced() {
        let mut app = ready();
        press_with(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.state.model.as_deref(), Some("c/d:free"));
        app.handle(Msg::Models(OPEN, Ok(vec![model(OPEN, "a/b:free")])));
        assert_eq!(app.state.model.as_deref(), Some("a/b:free"));
        assert!(app.notice.is_some());
    }

    #[test]
    fn key_is_trimmed_and_removed_from_the_input() {
        let mut app = ready();
        press(&mut app, KeyCode::F(3));
        write(&mut app, " sk-1 ");
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            [Command::SaveKey(OPEN, "sk-1".into())]
        );
        assert_eq!(app.key_input.text(), "");
    }

    #[test]
    fn changing_provider_clears_a_half_written_key() {
        let mut app = ready();
        press(&mut app, KeyCode::F(3));
        write(&mut app, "sk-1");
        press(&mut app, KeyCode::Down);
        assert_eq!(app.settings_provider, Provider::Nvidia);
        assert!(press(&mut app, KeyCode::Enter).is_empty());
    }

    #[test]
    fn suggests_another_provider_but_never_switches_alone() {
        let mut app = ready();
        add_groq(&mut app);
        assert_eq!(app.state.provider, OPEN);
        let id = ask(&mut app);
        busy(&mut app, id);
        assert_eq!(app.state.provider, OPEN);
        assert!(app.notice.as_deref().unwrap().contains("Ctrl+R"));

        let commands = press_with(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert_eq!(app.state.provider, Provider::Groq);
        assert!(matches!(
            &commands[1],
            Command::Send { provider: Provider::Groq, messages, .. } if messages.len() == 1
        ));
    }

    #[test]
    fn stopping_a_silent_model_suggests_another() {
        let mut app = ready();
        add_groq(&mut app);
        ask(&mut app);
        press(&mut app, KeyCode::Esc);
        assert!(app.notice.as_deref().unwrap().contains("g/1"));
        assert_eq!(app.input.text(), "hola");
    }

    #[test]
    fn stops_suggesting_when_everything_failed() {
        let mut app = ready();
        let id = ask(&mut app);
        busy(&mut app, id);
        let commands = press_with(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        let Some(Command::Send { id, .. }) = commands.last() else {
            panic!("se esperaba un envío");
        };
        busy(&mut app, *id);
        assert_eq!(app.notice.as_deref(), Some("[429]"));
    }

    #[test]
    fn lock_only_affects_openrouter() {
        let mut app = ready();
        add_groq(&mut app);
        app.state.lock = Some("coste".into());
        write(&mut app, "hola");
        assert!(press(&mut app, KeyCode::Enter).is_empty());
        app.state.provider = Provider::Groq;
        assert_eq!(press(&mut app, KeyCode::Enter).len(), 1);
    }

    #[test]
    fn models_without_key_are_hidden_and_first_key_selects_one() {
        let mut app = App::new(State::default(), History::default());
        for provider in Provider::ALL {
            app.handle(Msg::Key(provider, KeyStatus::Missing));
        }
        add_groq(&mut app);
        assert_eq!(app.state.model.as_deref(), Some("g/1"));
        app.handle(Msg::KeyDeleted(Provider::Groq, Ok(())));
        assert_eq!(app.available_models().count(), 0);
    }

    #[test]
    fn bridge_sends_counts_and_keeps_the_question() {
        let mut app = ready();
        press(&mut app, KeyCode::F(4));
        press_with(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
        write(&mut app, "hola");
        let sent = press(&mut app, KeyCode::Enter);
        assert_eq!(sent, [Command::BridgeSend(Site::Qwen, "hola".into())]);
        app.handle(Msg::BridgeSent(Site::Qwen, Ok(())));
        let total = app.history.total("qwen-web", usage::today(), 1);
        assert_eq!(total.requests, 1);
        assert_eq!(app.bridge.input.text(), "hola");
    }

    #[test]
    fn bridge_writes_only_after_accepting_changes() {
        let mut app = ready();
        press(&mut app, KeyCode::F(4));
        let read = press_with(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(read, [Command::BridgeRead]);
        let changes = || Reply::Changes(vec![]);

        assert!(app.handle(Msg::BridgeReply(Ok(changes()))).is_empty());
        assert!(press(&mut app, KeyCode::Esc).is_empty());
        assert!(app.bridge.reply.is_none());

        app.handle(Msg::BridgeReply(Ok(changes())));
        assert!(app.handle(Msg::Pasted('\n')).is_empty());
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            [Command::BridgeApply(vec![])]
        );

        app.handle(Msg::BridgeReply(Ok(Reply::Text("hola".into()))));
        assert!(press(&mut app, KeyCode::Enter).is_empty());
    }

    #[test]
    fn counts_requests_and_tokens() {
        let mut app = ready();
        let id = ask(&mut app);
        stream(&mut app, id, StreamEvent::Accepted);
        let tokens = serde_json::from_value(json!({"total_tokens": 7, "cost": 0})).unwrap();
        stream(&mut app, id, StreamEvent::Usage(tokens));
        let total = app.history.total(OPEN.key_name(), usage::today(), 7);
        assert_eq!((total.requests, total.tokens), (1, 7));
    }
}
