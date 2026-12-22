use std::{collections::VecDeque, time::Instant};

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::{
    chats::{self, Chat, Entry, Summary},
    codex,
    commands::{self, Info},
    editor::Editor,
    provider::{
        Failure, KeyInfo, Limits, Message, Model, Provider, Role, StreamEvent, ToolCall, ToolUse,
    },
    store::State,
    tools::{self, Action, Outcome},
    usage::{self, Count, History},
};

const PREFERRED_MODEL: &str = "z-ai/glm-5.3:free";
/// Peticiones seguidas que puede hacer el agente antes de pararse.
const MAX_STEPS: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Chat,
    Usage,
    Settings,
    Chats,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Chat, Tab::Usage, Tab::Settings, Tab::Chats];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Chat => "Chat",
            Tab::Usage => "Usos",
            Tab::Settings => "Ajustes",
            Tab::Chats => "Charlas",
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
    Tool {
        id: u64,
        outcome: Outcome,
    },
    Chats(Result<(Vec<Summary>, usize), String>),
    ChatOpened {
        id: String,
        result: Result<OpenedChat, String>,
    },
}

pub struct OpenedChat {
    pub chat: Chat,
    /// Carpeta en la que se trabaja ahora.
    pub folder: String,
    /// La carpeta de la conversación ya no existe y se mantiene la actual.
    pub is_folder_missing: bool,
}

/// Lo que espera el permiso del usuario, según quién lo vaya a hacer.
#[derive(Debug)]
pub enum Permission {
    Tool(Action),
    Codex(codex::Approval),
}

/// Trabajo que la aplicación pide hacer fuera de la interfaz.
#[derive(Debug, PartialEq)]
pub enum Command {
    LoadModels(Provider),
    CheckKey(Provider),
    /// Abre Codex un momento para consultar la cuenta y el cupo.
    CheckCodex,
    /// Responde a un permiso pedido por Codex.
    AnswerCodex(bool),
    SaveKey(Provider, String),
    DeleteKey(Provider),
    Send {
        id: u64,
        provider: Provider,
        model: String,
        messages: Vec<Message>,
        tools: ToolUse,
    },
    /// Hace lo que solo lee, o prepara lo que necesita permiso.
    PrepareTool {
        id: u64,
        call: ToolCall,
    },
    /// Ejecuta una acción permitida por el usuario.
    RunAction {
        id: u64,
        action: Action,
    },
    Cancel,
    SaveState(State),
    SaveUsage,
    SaveChat(String, Chat),
    ListChats,
    /// Carga una conversación y cambia a su carpeta.
    OpenChat(String),
    DeleteChat(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Waiting,
    Thinking,
    Writing,
    UsingTools,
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
    /// Identificador de la conversación actual, cuando ya tiene mensajes.
    pub chat_id: Option<String>,
    pub chats: Vec<Summary>,
    pub selected_chat: usize,
    /// Conversación que se borrará si se confirma.
    delete_armed: Option<String>,
    /// Clave que se borrará si se confirma.
    key_delete_armed: bool,
    pub activity: Activity,
    /// En modo agente, la IA puede usar herramientas.
    pub agent: bool,
    /// Acción que espera el permiso del usuario.
    pub permission: Option<Permission>,
    pub permission_scroll: usize,
    /// Botón marcado: `true` es permitir. Empieza siempre en rechazar.
    pub permission_allow: bool,
    /// Comando marcado en el menú que aparece al escribir `/`.
    pub menu_index: usize,
    /// Herramientas pedidas en la última respuesta y aún sin resultado.
    pending: VecDeque<ToolCall>,
    steps: usize,
    pub sent_at: Option<Instant>,
    pub notice: Option<String>,
    /// Líneas desplazadas hacia arriba desde el final del chat.
    pub scroll: usize,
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
            models: state.codex_models.clone(),
            state,
            picker: None,
            keys: [const { KeyStatus::Checking }; Provider::ALL.len()],
            settings_provider: Provider::default(),
            key_input: Editor::default(),
            input: Editor::default(),
            entries: Vec::new(),
            chat_id: None,
            chats: Vec::new(),
            selected_chat: 0,
            delete_armed: None,
            key_delete_armed: false,
            activity: Activity::Idle,
            agent: false,
            permission: None,
            permission_scroll: 0,
            permission_allow: false,
            menu_index: 0,
            pending: VecDeque::new(),
            steps: 0,
            sent_at: None,
            notice: None,
            scroll: 0,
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

    /// Nombre legible del modelo elegido.
    pub fn model_name(&self) -> Option<&str> {
        let id = self.state.model.as_ref()?;
        let model = self
            .models
            .iter()
            .find(|model| model.provider == self.state.provider && model.id == *id);
        Some(model.map_or(id, |model| &model.name))
    }

    /// Modelos de los proveedores que tienen clave.
    pub fn available_models(&self) -> impl Iterator<Item = &Model> {
        self.models.iter().filter(|m| self.has_key(m.provider))
    }

    pub fn handle(&mut self, msg: Msg) -> Vec<Command> {
        // Guarda al terminar cada respuesta y tras cada paso del agente.
        let was_busy = self.is_busy();
        let is_step = matches!(
            msg,
            Msg::Tool {
                outcome: Outcome::Result(_),
                ..
            }
        );
        let mut commands = self.process(msg);
        if was_busy && (is_step || !self.is_busy()) {
            commands.extend(self.save_chat());
        }
        commands
    }

    /// Conversación lista para guardar, o `None` si no hay nada.
    pub fn save_chat(&self) -> Option<Command> {
        let mut entries = self.entries.clone();
        // Si se cierra a medias, cada herramienta pedida necesita respuesta.
        for call in &self.pending {
            entries.push(tool_result(call, "Interrumpido antes de terminar.".into()));
        }
        let chat = Chat::new(self.project.clone(), &entries)?;
        Some(Command::SaveChat(self.chat_id.clone()?, chat))
    }

    fn process(&mut self, msg: Msg) -> Vec<Command> {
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
            Msg::Tool { id, outcome } if id == self.request => self.handle_tool(outcome),
            Msg::Tool { .. } => vec![],
            Msg::Chats(Ok((chats, damaged))) => {
                self.selected_chat = self.selected_chat.min(chats.len().saturating_sub(1));
                self.chats = chats;
                if damaged > 0 {
                    self.notice = Some(format!("No se han podido leer {damaged} charlas."));
                }
                vec![]
            }
            Msg::ChatOpened {
                id,
                result: Ok(opened),
            } => {
                self.open_chat(id, opened);
                vec![]
            }
            Msg::Chats(Err(error))
            | Msg::ChatOpened {
                result: Err(error), ..
            } => {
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
        let code = key.code;
        // Con el menú de comandos abierto, Tab completa el nombre.
        if code == KeyCode::Tab
            && let Some(info) = self.menu().get(self.menu_index)
        {
            self.input.set(info.name.into());
            self.menu_index = 0;
            return vec![];
        }
        match code {
            KeyCode::Tab => self.tab = self.tab.next(),
            KeyCode::BackTab => self.tab = self.tab.previous(),
            _ => {
                return match self.tab {
                    Tab::Chat => self.handle_chat_key(code, control),
                    Tab::Usage => self.handle_usage_key(code),
                    Tab::Settings => self.handle_settings_key(code, control),
                    Tab::Chats => self.handle_chats_key(code),
                };
            }
        }
        self.notice = None;
        self.delete_armed = None;
        if self.tab == Tab::Chats {
            return vec![Command::ListChats];
        }
        vec![]
    }

    fn handle_chats_key(&mut self, code: KeyCode) -> Vec<Command> {
        let armed = self.delete_armed.take();
        let last = self.chats.len().saturating_sub(1);
        match code {
            KeyCode::Up => self.selected_chat = self.selected_chat.saturating_sub(1),
            KeyCode::Down => self.selected_chat = (self.selected_chat + 1).min(last),
            KeyCode::Enter | KeyCode::Delete => {
                let Some(chat) = self.chats.get(self.selected_chat) else {
                    return vec![];
                };
                let id = chat.id.clone();
                if code == KeyCode::Enter {
                    return self.request_chat(id);
                }
                if armed.as_ref() == Some(&id) {
                    return self.delete_chat(id);
                }
                self.notice = Some(format!(
                    "Pulsa Supr otra vez para borrar «{}». No se puede deshacer.",
                    chat.title
                ));
                self.delete_armed = Some(id);
                return vec![];
            }
            _ => {}
        }
        self.notice = None;
        vec![]
    }

    /// Comandos que encajan con lo escrito en el chat.
    pub fn menu(&self) -> Vec<&'static Info> {
        if self.tab == Tab::Chat && self.picker.is_none() && self.permission.is_none() {
            commands::matching(self.input.text())
        } else {
            vec![]
        }
    }

    fn handle_menu_key(&mut self, code: KeyCode, menu: &[&Info]) -> Option<Vec<Command>> {
        match code {
            KeyCode::Up => self.menu_index = self.menu_index.saturating_sub(1),
            KeyCode::Down => self.menu_index = (self.menu_index + 1).min(menu.len() - 1),
            KeyCode::Esc => {
                self.input.take();
                self.menu_index = 0;
            }
            KeyCode::Enter => {
                let info = menu.get(self.menu_index)?;
                self.input.take();
                self.menu_index = 0;
                self.notice = None;
                return Some(self.run_command(info.action));
            }
            _ => return None,
        }
        Some(vec![])
    }

    fn run_command(&mut self, action: commands::Action) -> Vec<Command> {
        use commands::Action;
        let needs_idle = matches!(action, Action::Model | Action::Agent | Action::Retry);
        if needs_idle && self.is_busy() {
            self.notice = Some("Espera a que termine la respuesta, o detenla con Esc.".into());
            return vec![];
        }
        match action {
            Action::Model => return self.open_picker(),
            Action::Agent => {
                self.agent = !self.agent;
                self.notice = Some(if self.agent {
                    format!("Agente activado en {}. Te pedirá permiso.", self.project)
                } else {
                    "Agente desactivado.".into()
                });
            }
            Action::New => return self.new_conversation(),
            Action::Retry => return self.retry(),
            Action::Chats => {
                self.tab = Tab::Chats;
                return vec![Command::ListChats];
            }
            Action::Usage => self.tab = Tab::Usage,
            Action::Settings => self.tab = Tab::Settings,
            Action::Unlock if self.state.lock.is_some() => {
                self.state.lock = None;
                self.notice = Some("OpenRouter desbloqueado.".into());
                return vec![self.save_state()];
            }
            Action::Unlock => self.notice = Some("OpenRouter no está bloqueado.".into()),
            Action::Exit => self.should_quit = true,
        }
        vec![]
    }

    fn request_chat(&mut self, id: String) -> Vec<Command> {
        if self.is_busy() {
            self.notice =
                Some("Hay una respuesta en marcha. Páralo antes en el chat (Esc).".into());
            return vec![];
        }
        vec![Command::OpenChat(id)]
    }

    fn delete_chat(&mut self, id: String) -> Vec<Command> {
        if self.chat_id.as_ref() == Some(&id) {
            if self.is_busy() {
                self.notice = Some("Esta charla está en uso ahora mismo.".into());
                return vec![];
            }
            self.clear_conversation();
        }
        self.notice = Some("Charla borrada.".into());
        vec![Command::DeleteChat(id), Command::ListChats]
    }

    fn open_chat(&mut self, id: String, opened: OpenedChat) {
        // Pudo empezar otra respuesta mientras se cargaba.
        if self.is_busy() {
            return;
        }
        self.clear_conversation();
        self.entries = opened.chat.messages;
        self.chat_id = Some(id);
        self.project = opened.folder;
        self.tab = Tab::Chat;
        if opened.is_folder_missing {
            self.agent = false;
            self.notice = Some(format!(
                "La carpeta {} ya no existe. Sigues en {}.",
                opened.chat.folder, self.project
            ));
        }
    }

    fn clear_conversation(&mut self) {
        self.entries.clear();
        self.chat_id = None;
        self.scroll = 0;
        self.notice = None;
        self.suggestion = None;
        self.failed.clear();
    }

    fn handle_chat_key(&mut self, code: KeyCode, control: bool) -> Vec<Command> {
        if self.permission.is_some() {
            return self.handle_permission_key(code);
        }
        let menu = self.menu();
        if !menu.is_empty()
            && let Some(commands) = self.handle_menu_key(code, &menu)
        {
            return commands;
        }
        match code {
            KeyCode::Esc if self.is_busy() => return self.cancel(),
            KeyCode::Enter if commands::is_command(self.input.text()) => {
                self.notice = Some("Ese comando no existe. Escribe / para verlos todos.".into());
            }
            KeyCode::Enter if self.can_resume() => return self.resume(),
            KeyCode::Enter => return self.send(),
            KeyCode::Up => self.scroll += 1,
            KeyCode::Down => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            _ => {
                edit(&mut self.input, code, control);
                self.menu_index = 0;
            }
        }
        vec![]
    }

    /// Para permitir hay que cambiar de botón: un Intro despistado rechaza.
    fn handle_permission_key(&mut self, code: KeyCode) -> Vec<Command> {
        match code {
            KeyCode::Left | KeyCode::Right => self.permission_allow = !self.permission_allow,
            KeyCode::Enter => {
                let is_allowed = std::mem::take(&mut self.permission_allow);
                let id = self.request;
                // El tiempo que se muestra pasa a ser el de esta acción.
                self.sent_at = Some(Instant::now());
                return match (self.permission.take(), is_allowed) {
                    (Some(Permission::Codex(_)), _) => vec![Command::AnswerCodex(is_allowed)],
                    (Some(Permission::Tool(action)), true) => {
                        vec![Command::RunAction { id, action }]
                    }
                    (Some(Permission::Tool(_)), false) => self.tool_finished(
                        "El usuario ha rechazado esta acción. No la repitas: propón otra cosa o pregunta."
                            .into(),
                    ),
                    (None, _) => vec![],
                };
            }
            KeyCode::Esc => return self.cancel(),
            KeyCode::Up => self.permission_scroll = self.permission_scroll.saturating_sub(1),
            KeyCode::Down => self.permission_scroll += 1,
            KeyCode::PageUp => self.permission_scroll = self.permission_scroll.saturating_sub(10),
            KeyCode::PageDown => self.permission_scroll += 10,
            _ => {}
        }
        vec![]
    }

    fn handle_usage_key(&mut self, code: KeyCode) -> Vec<Command> {
        match code {
            KeyCode::Char('r') => {
                let with_key = Provider::ALL.into_iter().filter(|p| *p != Provider::Codex);
                let mut commands: Vec<_> = with_key.map(Command::CheckKey).collect();
                commands.push(Command::CheckCodex);
                commands
            }
            _ => vec![],
        }
    }

    fn handle_settings_key(&mut self, code: KeyCode, control: bool) -> Vec<Command> {
        let armed = std::mem::take(&mut self.key_delete_armed);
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
            // Codex no usa clave: tiene su propio inicio de sesión.
            KeyCode::Enter if provider == Provider::Codex => {
                self.key_input.take();
                self.notice = Some("Consultando Codex…".into());
                return vec![Command::CheckCodex];
            }
            _ if provider == Provider::Codex => {}
            KeyCode::Enter => {
                let key = self.key_input.take().trim().to_owned();
                if key.is_empty() {
                    return vec![];
                }
                self.notice = Some("Comprobando la clave…".into());
                return vec![Command::SaveKey(provider, key)];
            }
            KeyCode::Delete if self.key_input.text().is_empty() => {
                if armed {
                    return vec![Command::DeleteKey(provider)];
                }
                if self.has_key(provider) {
                    self.key_delete_armed = true;
                    self.notice = Some(format!(
                        "Pulsa Supr otra vez para borrar la clave de {}.",
                        provider.name()
                    ));
                }
            }
            _ => edit(&mut self.key_input, code, control),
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
                "Añade una clave con /settings para ver modelos.".into()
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

    /// Repite la última pregunta sin respuesta con el modelo propuesto.
    fn retry(&mut self) -> Vec<Command> {
        if !self.can_resume() {
            self.notice = Some("No hay ninguna pregunta pendiente de respuesta.".into());
            return vec![];
        }
        let mut commands = vec![];
        if let Some((provider, model)) = self.suggestion.take() {
            commands.push(self.select(provider, model));
        }
        commands.extend(self.resume());
        commands
    }

    fn new_conversation(&mut self) -> Vec<Command> {
        let mut commands = vec![];
        if self.is_busy() {
            commands = self.cancel();
            commands.extend(self.save_chat());
        }
        self.clear_conversation();
        commands
    }

    fn send(&mut self) -> Vec<Command> {
        if self.is_busy() || self.input.text().trim().is_empty() || !self.is_ready() {
            return vec![];
        }
        let question = self.input.take().trim().to_owned();
        self.push(Message::new(Role::User, question));
        self.chat_id.get_or_insert_with(chats::new_id);
        self.steps = 0;
        self.request_reply()
    }

    /// El agente se quedó a medias tras usar una herramienta, o Brisa se cerró
    /// antes de recibir la respuesta.
    fn can_resume(&self) -> bool {
        !self.is_busy()
            && self.input.text().trim().is_empty()
            && self
                .entries
                .last()
                .is_some_and(|entry| matches!(entry.message.role, Role::Tool | Role::User))
    }

    fn resume(&mut self) -> Vec<Command> {
        if !self.is_ready() {
            return vec![];
        }
        self.steps = 0;
        self.request_reply()
    }

    /// Comprueba que se puede enviar; si no, explica por qué.
    fn is_ready(&mut self) -> bool {
        let provider = self.state.provider;
        if self.is_locked(provider) {
            self.notice = Some("OpenRouter está bloqueado. Mira /settings.".into());
            return false;
        }
        if !self.has_key(provider) {
            self.notice = Some(missing_key(provider));
            return false;
        }
        if self.state.model.is_none() {
            self.notice = Some("Elige un modelo con /model.".into());
            return false;
        }
        true
    }

    fn request_reply(&mut self) -> Vec<Command> {
        let provider = self.state.provider;
        let Some(model) = self.state.model.clone() else {
            return vec![];
        };
        let has_tools = self
            .entries
            .iter()
            .any(|entry| entry.message.role == Role::Tool);
        let tools = match (self.agent, has_tools) {
            (true, _) => ToolUse::Allowed,
            (false, true) => ToolUse::Forbidden,
            (false, false) => ToolUse::None,
        };
        let system = self
            .agent
            .then(|| Message::new(Role::System, tools::system_prompt().into()));
        let history = self.entries.iter().map(|entry| entry.message.clone());
        let messages = system.into_iter().chain(history).collect();
        self.push(Message::new(Role::Assistant, String::new()));
        self.steps += 1;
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
            tools,
        }]
    }

    fn push(&mut self, message: Message) {
        self.entries.push(Entry {
            message,
            note: None,
        });
    }

    fn handle_tool(&mut self, outcome: Outcome) -> Vec<Command> {
        match outcome {
            Outcome::Result(text) => self.tool_finished(text),
            Outcome::NeedsPermission(action) => {
                self.permission = Some(Permission::Tool(action));
                self.permission_allow = false;
                self.permission_scroll = 0;
                vec![]
            }
        }
    }

    /// Anota el resultado y pasa a la siguiente herramienta o a la IA.
    fn tool_finished(&mut self, result: String) -> Vec<Command> {
        self.add_tool_result(result);
        self.next_tool()
    }

    fn add_tool_result(&mut self, result: String) {
        if let Some(call) = self.pending.pop_front() {
            self.entries.push(tool_result(&call, result));
        }
    }

    fn next_tool(&mut self) -> Vec<Command> {
        if let Some(call) = self.pending.front() {
            self.activity = Activity::UsingTools;
            return vec![Command::PrepareTool {
                id: self.request,
                call: call.clone(),
            }];
        }
        if self.steps >= MAX_STEPS {
            self.activity = Activity::Idle;
            self.notice = Some(format!(
                "El agente se ha parado tras {MAX_STEPS} pasos para no gastar tu cupo. Pulsa Intro para continuar."
            ));
            return vec![];
        }
        self.request_reply()
    }

    fn cancel(&mut self) -> Vec<Command> {
        // Lo que aún llegue de esta petición se descartará por su número.
        self.request += 1;
        self.permission = None;
        if !self.pending.is_empty() {
            // Cada herramienta pedida necesita una respuesta en el historial.
            while !self.pending.is_empty() {
                self.add_tool_result(
                    "Detenido por el usuario; puede haberse hecho en parte.".into(),
                );
            }
            self.activity = Activity::Idle;
            self.notice =
                Some("Agente detenido. Escribe qué hacer, o pulsa Intro para continuar.".into());
            return vec![Command::Cancel];
        }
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
            StreamEvent::Models(models) => {
                return self.models_loaded(provider, Ok(models.clone()));
            }
            StreamEvent::Account(info) => {
                self.keys[provider.index()] = KeyStatus::Valid(info.clone());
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
            StreamEvent::Approval(approval) => {
                self.permission = Some(Permission::Codex(approval));
                self.permission_allow = false;
                self.permission_scroll = 0;
                vec![]
            }
            StreamEvent::ToolCalls(calls) => {
                if let Some(entry) = self.entries.last_mut() {
                    entry.message.tool_calls = calls.clone();
                    self.pending = calls.into();
                }
                vec![]
            }
            StreamEvent::Done { .. } if !self.pending.is_empty() => {
                self.failed.clear();
                let mut commands = refresh_key(provider);
                commands.extend(self.next_tool());
                commands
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
            StreamEvent::Accepted
            | StreamEvent::Limits(_)
            | StreamEvent::Account(_)
            | StreamEvent::Models(_)
            | StreamEvent::Usage(_) => {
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
                message = format!("{message} /retry: probar con {name} ({}).", provider.name());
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
                // La pregunta sigue en la charla para poder repetirla.
                self.notice = Some(format!("{error} Intro: reintentar."));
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
            Err(error) if provider == Provider::Codex => {
                self.keys[provider.index()] = KeyStatus::Problem(error);
                return vec![];
            }
            Err(error) => {
                self.notice = Some(error);
                return vec![];
            }
        };
        let is_news = provider == Provider::Codex && self.state.codex_models != models;
        if is_news {
            self.state.codex_models.clone_from(&models);
        }
        if self.models_chosen(provider, models) || is_news {
            vec![self.save_state()]
        } else {
            vec![]
        }
    }

    /// Sustituye los modelos del proveedor y, si hace falta, cambia el elegido.
    /// Devuelve `true` si ha cambiado.
    fn models_chosen(&mut self, provider: Provider, models: Vec<Model>) -> bool {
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
            return false;
        }
        if let Some(old) = selected.filter(|old| is_current && old != codex::OLD_MODEL) {
            self.notice = Some(format!(
                "{old} ya no está disponible gratis. Revisa el modelo con /model."
            ));
        }
        self.state.provider = provider;
        self.state.model = default;
        true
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

fn tool_result(call: &ToolCall, result: String) -> Entry {
    Entry {
        message: Message {
            tool_call_id: Some(call.id.clone()),
            ..Message::new(Role::Tool, result)
        },
        note: None,
    }
}

pub fn missing_key(provider: Provider) -> String {
    if provider == Provider::Codex {
        return "No se encuentra Codex. Instálalo y ejecuta `codex login`.".into();
    }
    format!(
        "Falta la clave de {}. Añádela con /settings.",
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

    fn slash(app: &mut App, command: &str) -> Vec<Command> {
        write(app, command);
        press(app, KeyCode::Enter)
    }

    fn allow(app: &mut App) -> Vec<Command> {
        press(app, KeyCode::Right);
        press(app, KeyCode::Enter)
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
    fn tabs_wrap_in_both_directions() {
        let mut app = ready();
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.tab, Tab::Chats);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.tab, Tab::Chat);
        app.tab = Tab::ALL[1];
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
        assert!(matches!(
            commands[..],
            [Command::CheckKey(OPEN), Command::SaveChat(..)]
        ));

        write(&mut app, "más");
        let Some(Command::Send { messages, .. }) = press(&mut app, KeyCode::Enter).pop() else {
            panic!("se esperaba un envío");
        };
        let texts: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(texts, ["hola", "buenas", "más"]);
    }

    #[test]
    fn failure_without_text_keeps_the_question_to_retry() {
        let mut app = ready();
        let id = ask(&mut app);
        stream(
            &mut app,
            id,
            StreamEvent::Failed(String::from("[429]").into()),
        );
        assert!(app.entries.len() == 1 && !app.is_busy());
        assert_eq!(app.notice.as_deref(), Some("[429] Intro: reintentar."));
        let commands = press(&mut app, KeyCode::Enter);
        assert!(matches!(
            &commands[..],
            [Command::Send { messages, .. }] if messages.len() == 1
        ));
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
        app.input.take();
        slash(&mut app, "/unlock");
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
        slash(&mut app, "/model");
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
        app.tab = Tab::ALL[2];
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
        app.tab = Tab::ALL[2];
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
        assert!(app.notice.as_deref().unwrap().contains("/retry"));

        let commands = slash(&mut app, "/retry");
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
        assert!(app.can_resume());
    }

    #[test]
    fn stops_suggesting_when_everything_failed() {
        let mut app = ready();
        let id = ask(&mut app);
        busy(&mut app, id);
        let commands = slash(&mut app, "/retry");
        let Some(Command::Send { id, .. }) = commands.last() else {
            panic!("se esperaba un envío");
        };
        busy(&mut app, *id);
        assert_eq!(app.notice.as_deref(), Some("[429] Intro: reintentar."));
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

    /// Pregunta en modo agente y recibe las peticiones de herramientas.
    fn agent_with_calls(app: &mut App, count: usize) -> Vec<Command> {
        slash(app, "/agent");
        let id = ask(app);
        let calls = (0..count)
            .map(|n| ToolCall::new(&n.to_string(), "run_command", "{}"))
            .collect();
        stream(app, id, StreamEvent::ToolCalls(calls));
        stream(app, id, StreamEvent::Done { truncated: false })
    }

    fn outcome(app: &mut App, outcome: Outcome) -> Vec<Command> {
        let id = app.request;
        app.handle(Msg::Tool { id, outcome })
    }

    fn needs_permission() -> Outcome {
        Outcome::NeedsPermission(Action::Run("dir".into()))
    }

    #[test]
    fn agent_asks_before_acting_and_returns_the_results() {
        let mut app = ready();
        let commands = agent_with_calls(&mut app, 2);
        assert!(matches!(commands[..], [_, Command::PrepareTool { .. }]));
        assert!(outcome(&mut app, needs_permission()).is_empty());

        // Escribir o moverse por los botones no concede el permiso.
        for code in [KeyCode::Right, KeyCode::Left, KeyCode::Char('y')] {
            assert!(press(&mut app, code).is_empty());
            assert!(app.permission.is_some());
        }
        let commands = allow(&mut app);
        assert!(matches!(commands[..], [Command::RunAction { .. }]));
        let commands = outcome(&mut app, Outcome::Result("bien".into()));
        assert!(matches!(
            commands[..],
            [Command::PrepareTool { .. }, Command::SaveChat(..)]
        ));

        outcome(&mut app, needs_permission());
        let commands = press(&mut app, KeyCode::Enter);
        let [
            Command::Send {
                messages, tools, ..
            },
        ] = &commands[..]
        else {
            panic!("se esperaba un envío: {commands:?}");
        };
        assert_eq!(*tools, ToolUse::Allowed);
        assert_eq!(messages[0].role, Role::System);
        assert_eq!(messages[3].tool_call_id.as_deref(), Some("0"));
        assert!(messages[4].content.contains("rechazado"));
    }

    #[test]
    fn codex_permissions_go_back_to_codex() {
        for answer in [true, false] {
            let mut app = ready();
            let id = ask(&mut app);
            let approval = codex::Approval::Run {
                command: "dir".into(),
                reason: None,
            };
            stream(&mut app, id, StreamEvent::Approval(approval.clone()));
            let commands = if answer {
                allow(&mut app)
            } else {
                press(&mut app, KeyCode::Enter)
            };
            assert_eq!(commands, [Command::AnswerCodex(answer)]);
            assert!(app.permission.is_none() && app.is_busy());

            stream(&mut app, id, StreamEvent::Approval(approval));
            assert!(press(&mut app, KeyCode::Esc).contains(&Command::Cancel));
            assert!(app.permission.is_none() && !app.is_busy());
        }
    }

    #[test]
    fn stopping_the_agent_answers_every_call_and_can_resume() {
        let mut app = ready();
        agent_with_calls(&mut app, 2);
        outcome(&mut app, needs_permission());
        assert!(matches!(
            press(&mut app, KeyCode::Esc)[..],
            [Command::Cancel, Command::SaveChat(..)]
        ));
        assert!(!app.is_busy() && app.permission.is_none());
        let results = app.entries.iter().filter(|e| e.message.role == Role::Tool);
        assert_eq!(results.count(), 2);
        // Un resultado que llega tarde se descarta.
        let late = Outcome::Result("tarde".into());
        let id = app.request - 1;
        assert!(app.handle(Msg::Tool { id, outcome: late }).is_empty());
        assert!(matches!(
            press(&mut app, KeyCode::Enter)[..],
            [Command::Send { .. }]
        ));
    }

    #[test]
    fn stopping_just_as_calls_arrive_leaves_nothing_pending() {
        let mut app = ready();
        slash(&mut app, "/agent");
        let id = ask(&mut app);
        let calls = vec![ToolCall::new("1", "list_files", "{}")];
        stream(&mut app, id, StreamEvent::ToolCalls(calls));
        press(&mut app, KeyCode::Esc);
        assert!(app.pending.is_empty() && app.can_resume());
    }

    #[test]
    fn failure_after_a_tool_keeps_the_work_done() {
        let mut app = ready();
        agent_with_calls(&mut app, 1);
        outcome(&mut app, Outcome::Result("bien".into()));
        let id = app.request;
        busy(&mut app, id);
        assert_eq!(app.entries.len(), 3);
        let commands = slash(&mut app, "/retry");
        assert!(matches!(commands[..], [_, Command::Send { .. }]));
        assert_eq!(app.state.model.as_deref(), Some("c/d:free"));
    }

    #[test]
    fn agent_stops_after_too_many_steps() {
        let mut app = ready();
        agent_with_calls(&mut app, 1);
        app.steps = MAX_STEPS;
        let commands = outcome(&mut app, Outcome::Result("x".into()));
        assert!(matches!(commands[..], [Command::SaveChat(..)]));
        assert!(!app.is_busy() && app.can_resume());
    }

    #[test]
    fn tools_are_forbidden_outside_agent_mode() {
        let mut app = ready();
        agent_with_calls(&mut app, 1);
        press(&mut app, KeyCode::Esc);
        slash(&mut app, "/agent");
        write(&mut app, "otra");
        let commands = press(&mut app, KeyCode::Enter);
        assert!(matches!(
            commands[..],
            [Command::Send {
                tools: ToolUse::Forbidden,
                ..
            }]
        ));
    }

    fn summary(id: &str) -> Summary {
        Summary {
            id: id.into(),
            title: id.into(),
            folder: "C:/x".into(),
            updated: 0,
            messages: 1,
        }
    }

    fn opened(is_folder_missing: bool) -> OpenedChat {
        let entry = |role, text: &str| Entry {
            message: Message::new(role, text.into()),
            note: None,
        };
        let entries = [entry(Role::User, "vieja"), entry(Role::Assistant, "sí")];
        OpenedChat {
            chat: Chat::new("C:/otra".into(), &entries).unwrap(),
            folder: "C:/otra".into(),
            is_folder_missing,
        }
    }

    #[test]
    fn every_question_of_a_chat_goes_to_the_same_file() {
        let mut app = ready();
        let mut ids = Vec::new();
        for _ in 0..2 {
            let id = ask(&mut app);
            stream(&mut app, id, StreamEvent::Text("a".into()));
            let commands = stream(&mut app, id, StreamEvent::Done { truncated: false });
            let Some(Command::SaveChat(id, _)) = commands.last() else {
                panic!("no se ha guardado: {commands:?}");
            };
            ids.push(id.clone());
        }
        assert_eq!(ids[0], ids[1]);
        slash(&mut app, "/new");
        assert!(app.chat_id.is_none() && app.save_chat().is_none());
    }

    #[test]
    fn closing_halfway_saves_a_usable_chat() {
        let mut app = ready();
        agent_with_calls(&mut app, 2);
        let Some(Command::SaveChat(_, chat)) = app.save_chat() else {
            panic!("no se ha guardado");
        };
        let results = chat
            .messages
            .iter()
            .filter(|e| e.message.role == Role::Tool);
        assert_eq!(results.count(), 2);
    }

    #[test]
    fn opens_a_chat_with_its_folder() {
        let mut app = ready();
        assert_eq!(press(&mut app, KeyCode::BackTab), [Command::ListChats]);
        let list = vec![summary("1"), summary("2")];
        app.handle(Msg::Chats(Ok((list, 0))));
        press(&mut app, KeyCode::Down);
        let commands = press(&mut app, KeyCode::Enter);
        assert_eq!(commands, [Command::OpenChat("2".into())]);

        app.agent = true;
        for (is_missing, agent) in [(false, true), (true, false)] {
            app.handle(Msg::ChatOpened {
                id: "2".into(),
                result: Ok(opened(is_missing)),
            });
            assert_eq!((app.tab, app.agent), (Tab::Chat, agent));
            assert_eq!((app.project.as_str(), app.entries.len()), ("C:/otra", 2));
        }
        ask(&mut app);
        assert_eq!(app.chat_id.as_deref(), Some("2"));
    }

    #[test]
    fn does_not_open_another_chat_while_answering() {
        let mut app = ready();
        ask(&mut app);
        app.chats = vec![summary("1")];
        app.tab = Tab::Chats;
        assert!(press(&mut app, KeyCode::Enter).is_empty());
        app.handle(Msg::ChatOpened {
            id: "1".into(),
            result: Ok(opened(false)),
        });
        assert_eq!(app.entries[0].message.content, "hola");
    }

    #[test]
    fn deleting_a_chat_needs_two_presses_in_a_row() {
        let mut app = ready();
        app.chats = vec![summary("1"), summary("2")];
        app.tab = Tab::Chats;
        let delete = |app: &mut App| press(app, KeyCode::Delete);
        assert!(delete(&mut app).is_empty());
        press(&mut app, KeyCode::Down);
        assert!(delete(&mut app).is_empty());
        let commands = delete(&mut app);
        assert_eq!(commands[0], Command::DeleteChat("2".into()));
    }

    #[test]
    fn slash_menu_filters_completes_and_runs() {
        let mut app = ready();
        write(&mut app, "/");
        assert_eq!(app.menu().len(), commands::ALL.len());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Tab);
        assert_eq!((app.input.text(), app.tab), ("/agent", Tab::Chat));
        press(&mut app, KeyCode::Enter);
        assert!(app.agent && app.input.text().is_empty());

        assert_eq!(slash(&mut app, "/chats"), [Command::ListChats]);
        assert_eq!(app.tab, Tab::Chats);
        app.tab = Tab::Chat;
        slash(&mut app, "/nada");
        assert_eq!(app.input.text(), "/nada");
        press(&mut app, KeyCode::Esc);
        app.input.take();
        slash(&mut app, "/salir");
        assert!(app.should_quit);
    }

    #[test]
    fn deleting_a_key_needs_two_presses_in_a_row() {
        let mut app = ready();
        app.tab = Tab::Settings;
        assert!(press(&mut app, KeyCode::Delete).is_empty());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        assert!(press(&mut app, KeyCode::Delete).is_empty());
        let commands = press(&mut app, KeyCode::Delete);
        assert_eq!(commands, [Command::DeleteKey(OPEN)]);
    }

    #[test]
    fn codex_models_are_remembered_and_replace_the_old_name() {
        let state = State {
            provider: Provider::Codex,
            model: Some(codex::OLD_MODEL.into()),
            ..State::default()
        };
        let mut app = App::new(state, History::default());
        let status = || KeyStatus::Valid(KeyInfo::default());
        let commands = app.handle(Msg::Key(Provider::Codex, status()));
        assert_eq!(commands, [Command::LoadModels(Provider::Codex)]);
        let models = vec![model(Provider::Codex, "luna")];
        let commands = app.handle(Msg::Models(Provider::Codex, Ok(models)));
        assert!(matches!(commands[..], [Command::SaveState(_)]));
        assert_eq!(app.state.model.as_deref(), Some("luna"));
        assert!(app.notice.is_none());

        // La siguiente vez ya no hace falta abrir Codex para saberlos.
        let mut app = App::new(app.state, History::default());
        assert!(app.handle(Msg::Key(Provider::Codex, status())).is_empty());
        assert_eq!(app.available_models().count(), 1);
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
