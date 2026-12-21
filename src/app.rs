use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::{
    editor::Editor,
    openrouter::{KeyInfo, Message, Model, Role, StreamEvent},
    store::State,
};

const PREFERRED_MODEL: &str = "z-ai/glm-5.3:free";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Chat,
    Usage,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Chat, Tab::Usage, Tab::Settings];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Chat => "Chat",
            Tab::Usage => "Usos",
            Tab::Settings => "Ajustes",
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
    Models(Result<Vec<Model>, String>),
    Key(KeyStatus),
    KeySaved(Result<KeyInfo, String>),
    KeyDeleted(Result<(), String>),
    Stream {
        id: u64,
        event: StreamEvent,
    },
}

/// Trabajo que la aplicación pide hacer fuera de la interfaz.
#[derive(Debug, PartialEq)]
pub enum Command {
    LoadModels,
    CheckKey,
    SaveKey(String),
    DeleteKey,
    Send {
        id: u64,
        model: String,
        messages: Vec<Message>,
    },
    Cancel,
    SaveState(State),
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
    pub models_error: Option<String>,
    pub picker: Option<usize>,
    pub key: KeyStatus,
    pub key_input: Editor,
    pub input: Editor,
    pub entries: Vec<Entry>,
    pub activity: Activity,
    pub notice: Option<String>,
    /// Líneas desplazadas hacia arriba desde el final del chat.
    pub scroll: usize,
    pub session_tokens: u64,
    request: u64,
    /// Último gasto acumulado que comunicó OpenRouter para esta clave.
    known_usage: Option<f64>,
}

impl App {
    pub fn new(state: State) -> Self {
        Self {
            tab: Tab::Chat,
            should_quit: false,
            state,
            models: Vec::new(),
            models_error: None,
            picker: None,
            key: KeyStatus::Checking,
            key_input: Editor::default(),
            input: Editor::default(),
            entries: Vec::new(),
            activity: Activity::Idle,
            notice: None,
            scroll: 0,
            session_tokens: 0,
            request: 0,
            known_usage: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.activity != Activity::Idle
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
                    _ => {}
                }
                vec![]
            }
            Msg::Models(result) => self.models_loaded(result),
            Msg::Key(status) => self.key_checked(status),
            Msg::KeySaved(Ok(info)) => {
                self.known_usage = Some(info.usage);
                self.key = KeyStatus::Valid(info);
                self.notice = Some("Clave comprobada y guardada en Windows.".into());
                vec![]
            }
            Msg::KeySaved(Err(error)) => {
                self.notice = Some(format!("La clave no se ha guardado. {error}"));
                vec![Command::CheckKey]
            }
            Msg::KeyDeleted(Ok(())) => {
                self.key = KeyStatus::Missing;
                self.known_usage = None;
                self.notice = Some("Clave borrada de este equipo.".into());
                vec![]
            }
            Msg::KeyDeleted(Err(error)) => {
                self.notice = Some(error);
                vec![]
            }
            Msg::Stream { id, event } => self.handle_stream(id, event),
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
            KeyCode::F(number @ 1..=3) => self.tab = Tab::ALL[usize::from(number) - 1],
            _ => {
                return match self.tab {
                    Tab::Chat => self.handle_chat_key(key.code, control),
                    Tab::Usage => self.handle_usage_key(key.code),
                    Tab::Settings => self.handle_settings_key(key.code, control),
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
            KeyCode::Char('r') => vec![Command::CheckKey],
            _ => vec![],
        }
    }

    fn handle_settings_key(&mut self, code: KeyCode, control: bool) -> Vec<Command> {
        match code {
            KeyCode::Enter => {
                let key = self.key_input.take().trim().to_owned();
                if key.is_empty() {
                    return vec![];
                }
                self.notice = Some("Comprobando la clave…".into());
                return vec![Command::SaveKey(key)];
            }
            KeyCode::Char('d') if control => return vec![Command::DeleteKey],
            KeyCode::Char('u') if control && self.state.lock.is_some() => {
                self.state.lock = None;
                self.notice = Some("OpenRouter desbloqueado.".into());
                return vec![self.save_state()];
            }
            _ => edit(&mut self.key_input, code, control),
        }
        vec![]
    }

    fn open_picker(&mut self) -> Vec<Command> {
        if self.is_busy() {
            return vec![];
        }
        if self.models.is_empty() {
            self.notice = Some("Cargando modelos gratuitos…".into());
            return vec![Command::LoadModels];
        }
        let current = self
            .models
            .iter()
            .position(|model| Some(&model.id) == self.state.model.as_ref());
        self.picker = Some(current.unwrap_or(0));
        vec![]
    }

    fn handle_picker_key(&mut self, code: KeyCode) -> Vec<Command> {
        let Some(index) = self.picker else {
            return vec![];
        };
        match code {
            KeyCode::Up => self.picker = Some(index.saturating_sub(1)),
            KeyCode::Down => self.picker = Some((index + 1).min(self.models.len() - 1)),
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => {
                self.picker = None;
                self.state.model = Some(self.models[index].id.clone());
                return vec![self.save_state()];
            }
            _ => {}
        }
        vec![]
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
        if self.state.lock.is_some() {
            self.notice = Some("OpenRouter está bloqueado. Revisa Ajustes (F3).".into());
            return vec![];
        }
        if matches!(self.key, KeyStatus::Missing) {
            self.notice = Some("Falta la clave de OpenRouter. Añádela en Ajustes (F3).".into());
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
        self.notice = None;
        self.scroll = 0;
        vec![Command::Send {
            id: self.request,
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
        self.finish_with_error("Respuesta detenida.".into());
        vec![Command::Cancel, Command::CheckKey]
    }

    fn handle_stream(&mut self, id: u64, event: StreamEvent) -> Vec<Command> {
        // El coste se vigila siempre, aunque la petición ya se haya detenido.
        if let StreamEvent::Usage(usage) = &event {
            self.session_tokens += usage.total_tokens;
            if usage.charged() > 0.0 {
                return self.lock(format!(
                    "Una respuesta ha indicado un coste de ${}",
                    usage.charged()
                ));
            }
            if usage.cost.is_none() {
                self.notice = Some("OpenRouter no ha confirmado el coste.".into());
            }
            return vec![];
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
                    if truncated && let Some(entry) = self.entries.last_mut() {
                        entry.note = Some("Respuesta cortada por el límite del modelo.".into());
                    }
                }
                vec![Command::CheckKey]
            }
            StreamEvent::Failed(error) => {
                self.finish_with_error(error);
                vec![Command::CheckKey]
            }
            StreamEvent::Usage(_) => unreachable!("tratado arriba"),
        }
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

    fn models_loaded(&mut self, result: Result<Vec<Model>, String>) -> Vec<Command> {
        match result {
            Ok(models) => {
                self.models = models;
                self.models_error = None;
                self.picker = None;
            }
            Err(error) => {
                self.notice = Some(error.clone());
                self.models_error = Some(error);
                return vec![];
            }
        }
        let available = |id: &str| self.models.iter().any(|model| model.id == id);
        if self.state.model.as_deref().is_some_and(available) {
            return vec![];
        }
        if let Some(old) = &self.state.model {
            self.notice = Some(format!("{old} ya no es gratis. Revisa el modelo (Ctrl+O)."));
        }
        self.state.model = if available(PREFERRED_MODEL) {
            Some(PREFERRED_MODEL.into())
        } else {
            self.models.first().map(|model| model.id.clone())
        };
        vec![self.save_state()]
    }

    fn key_checked(&mut self, status: KeyStatus) -> Vec<Command> {
        let usage = match &status {
            KeyStatus::Valid(info) => Some(info.usage),
            _ => None,
        };
        self.key = status;
        let Some(usage) = usage else { return vec![] };
        let previous = self.known_usage.replace(usage);
        if previous.is_some_and(|previous| usage > previous) {
            return self.lock(format!("El gasto de la clave ha subido a ${usage}"));
        }
        vec![]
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

    fn model(id: &str) -> Model {
        serde_json::from_value(json!({"id": id, "name": id})).unwrap()
    }

    fn ready() -> App {
        let mut app = App::new(State::default());
        app.handle(Msg::Key(KeyStatus::Valid(KeyInfo::default())));
        app.handle(Msg::Models(Ok(vec![model("a/b:free"), model("c/d:free")])));
        app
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
        app.handle(Msg::Stream { id, event })
    }

    fn usage(cost: f64) -> StreamEvent {
        StreamEvent::Usage(serde_json::from_value(json!({"cost": cost})).unwrap())
    }

    #[test]
    fn tabs_wrap_and_function_keys_select() {
        let mut app = ready();
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.tab, Tab::Settings);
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
        assert_eq!(commands, [Command::CheckKey]);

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
        stream(&mut app, id, StreamEvent::Failed("[429]".into()));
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
        assert_eq!(commands, [Command::SaveState(app.state.clone())]);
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
        assert!(stream(&mut app, id, usage(0.0)).is_empty());
        assert!(app.state.lock.is_none());
    }

    #[test]
    fn rising_key_spend_locks() {
        let mut app = ready();
        let info = KeyInfo {
            usage: 0.5,
            ..KeyInfo::default()
        };
        app.handle(Msg::Key(KeyStatus::Valid(info)));
        assert!(app.state.lock.is_some());
    }

    #[test]
    fn missing_key_blocks_sending() {
        let mut app = ready();
        app.handle(Msg::Key(KeyStatus::Missing));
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
        app.handle(Msg::Models(Ok(vec![model("a/b:free")])));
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
            [Command::SaveKey("sk-1".into())]
        );
        assert_eq!(app.key_input.text(), "");
    }
}
