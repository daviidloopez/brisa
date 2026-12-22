mod app;
mod chats;
mod codex;
mod commands;
mod editor;
mod files;
mod logo;
mod provider;
mod store;
mod tools;
mod ui;
mod usage;

use std::{
    env, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use app::{App, Command, KeyStatus, Msg, OpenedChat};
use provider::{ChatRequest, Client, KeyInfo, Provider, StreamEvent, ToolUse};
use ratatui::{
    DefaultTerminal,
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
};
use tools::Outcome;

/// Pausa entre redibujados mientras llega una respuesta (unos 20 por segundo).
const STREAM_FRAME: Duration = Duration::from_millis(50);

/// En charlas largas cada dibujo cuesta más. Descansar diez veces lo que ha
/// tardado limita el gasto a una décima parte de un núcleo.
fn frame_pause(draw_time: Duration) -> Duration {
    (draw_time * 10).clamp(STREAM_FRAME, Duration::from_secs(1))
}

fn main() -> io::Result<()> {
    let root = project_root()?;
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, root);
    ratatui::restore();
    result
}

/// Carpeta indicada al abrir (`brisa C:\ruta`) o, si no, la actual.
fn project_root() -> io::Result<PathBuf> {
    let path = match env::args_os().nth(1) {
        Some(argument) => PathBuf::from(argument),
        None => env::current_dir()?,
    };
    let root = path.canonicalize()?;
    if root.is_dir() {
        Ok(root)
    } else {
        Err(io::Error::other("la ruta indicada no es una carpeta"))
    }
}

/// Ruta sin el prefijo técnico que añade Windows.
fn shown(path: &Path) -> String {
    path.display().to_string().replace(r"\\?\", "")
}

/// Espera bloqueada a que haya algo que hacer: en reposo no consume CPU.
fn run(terminal: &mut DefaultTerminal, root: PathBuf) -> io::Result<()> {
    let (sender, receiver) = mpsc::channel();
    let mut app = App::new(store::load_state(), store::load_usage());
    app.project = shown(&root);
    let mut worker = Worker::new(sender.clone(), root);
    for provider in Provider::ALL {
        worker.run(Command::CheckKey(provider), &mut app);
    }
    thread::spawn(move || read_input(&sender));

    while !app.should_quit {
        let started = Instant::now();
        terminal.draw(|frame| ui::draw(frame, &mut app))?;
        if app.is_busy() {
            thread::sleep(frame_pause(started.elapsed()));
        }
        let first = if app.is_busy() {
            // Despierta cada segundo solo para actualizar el tiempo de espera.
            match receiver.recv_timeout(Duration::from_secs(1)) {
                Err(RecvTimeoutError::Timeout) => continue,
                other => other.ok(),
            }
        } else {
            receiver.recv().ok()
        };
        let Some(first) = first else { break };
        // Agrupa todo lo pendiente en un solo redibujado.
        for msg in std::iter::once(first).chain(receiver.try_iter()) {
            for command in app.handle(msg) {
                worker.run(command, &mut app);
            }
        }
    }
    // Cerrar a mitad de una respuesta no debe perder la conversación.
    if let Some(command) = app.save_chat() {
        worker.run(command, &mut app);
    }
    if app.is_busy() {
        worker.run(Command::Cancel, &mut app);
        tools::wait_for_commands(Duration::from_secs(5));
    }
    Ok(())
}

fn read_input(sender: &Sender<Msg>) {
    while let Ok(event) = event::read() {
        let msg = match &event {
            Event::Key(key) if key.kind == KeyEventKind::Release => continue,
            Event::Key(key) => match pasted_char(key.code) {
                Some(c) => Msg::Pasted(c),
                None => Msg::Input(event),
            },
            Event::Resize(..) => Msg::Input(event),
            _ => continue,
        };
        if sender.send(msg).is_err() {
            return;
        }
    }
}

/// Windows entrega lo pegado como teclas sueltas. Si tras Intro o Tab ya hay
/// otro evento esperando, nadie ha podido teclearlo: es texto pegado.
fn pasted_char(code: KeyCode) -> Option<char> {
    let c = match code {
        KeyCode::Enter => '\n',
        KeyCode::Tab => '\t',
        _ => return None,
    };
    event::poll(Duration::from_millis(2))
        .unwrap_or(false)
        .then_some(c)
}

/// Ejecuta en hilos aparte lo que usa la red, para no congelar la interfaz.
struct Worker {
    client: Arc<Client>,
    sender: Sender<Msg>,
    cancelled: Arc<AtomicBool>,
    /// Decisiones del usuario para la sesión de Codex en curso.
    answers: Option<Sender<bool>>,
    root: Arc<PathBuf>,
}

impl Worker {
    fn new(sender: Sender<Msg>, root: PathBuf) -> Self {
        Self {
            client: Arc::new(Client::new()),
            sender,
            cancelled: Arc::default(),
            answers: None,
            root: Arc::new(root),
        }
    }

    fn spawn(&self, task: impl FnOnce(&Client, &Sender<Msg>) + Send + 'static) {
        let client = Arc::clone(&self.client);
        let sender = self.sender.clone();
        thread::spawn(move || task(&client, &sender));
    }

    /// Carga la charla y pasa a trabajar en su carpeta, si todavía existe.
    fn open_chat(&mut self, id: &str) -> io::Result<OpenedChat> {
        let chat = store::load_chat(id)?;
        let folder = Path::new(&chat.folder).canonicalize();
        let folder = folder.ok().filter(|folder| folder.is_dir());
        let is_folder_missing = folder.is_none();
        if let Some(folder) = folder {
            self.root = Arc::new(folder);
        }
        Ok(OpenedChat {
            chat,
            folder: shown(&self.root),
            is_folder_missing,
        })
    }

    fn run(&mut self, command: Command, app: &mut App) {
        match command {
            Command::LoadModels(provider) => self.spawn(move |client, sender| {
                let models = match provider {
                    Provider::Codex => codex::models(),
                    _ => require_key(provider).and_then(|key| client.free_models(provider, &key)),
                };
                send(sender, Msg::Models(provider, models));
            }),
            Command::CheckKey(provider) => self.spawn(move |client, sender| {
                send(sender, Msg::Key(provider, check_key(client, provider)));
            }),
            Command::CheckCodex => self.spawn(|_, sender| {
                let status = match codex::is_installed().then(codex::status) {
                    Some(Ok(info)) => KeyStatus::Valid(info),
                    Some(Err(error)) => KeyStatus::Problem(error),
                    None => KeyStatus::Missing,
                };
                send(sender, Msg::Key(Provider::Codex, status));
            }),
            Command::AnswerCodex(answer) => {
                // Solo falla si la sesión acaba de terminar.
                let _ = self.answers.as_ref().map(|answers| answers.send(answer));
            }
            Command::Send {
                id,
                provider: provider @ Provider::Codex,
                model,
                messages,
                tools,
                ..
            } => {
                self.cancelled = Arc::default();
                let cancelled = Arc::clone(&self.cancelled);
                let root = Arc::clone(&self.root);
                let (sender, answers) = mpsc::channel();
                self.answers = Some(sender);
                self.spawn(move |_, sender| {
                    let request = codex::Request {
                        model: &model,
                        messages: &messages,
                        project: (tools == ToolUse::Allowed).then_some(root.as_path()),
                    };
                    codex::chat(&request, &answers, &cancelled, |event| {
                        send(
                            sender,
                            Msg::Stream {
                                id,
                                provider,
                                event,
                            },
                        );
                    });
                });
            }
            Command::SaveKey(provider, key) => self.spawn(move |client, sender| {
                let result: Result<KeyInfo, String> = client
                    .validate_new_key(provider, &key)
                    .and_then(|info| store::save_key(provider, &key).map(|()| info));
                send(sender, Msg::KeySaved(provider, result));
            }),
            Command::DeleteKey(provider) => {
                let result = store::delete_key(provider);
                send(&self.sender, Msg::KeyDeleted(provider, result));
            }
            Command::Cancel => self.cancelled.store(true, Ordering::Relaxed),
            Command::Send {
                id,
                provider,
                model,
                messages,
                tools,
            } => {
                self.cancelled = Arc::default();
                let cancelled = Arc::clone(&self.cancelled);
                self.spawn(move |client, sender| {
                    let emit = |event| {
                        send(
                            sender,
                            Msg::Stream {
                                id,
                                provider,
                                event,
                            },
                        )
                    };
                    match require_key(provider) {
                        Ok(key) => {
                            let request = ChatRequest {
                                provider,
                                model: &model,
                                messages: &messages,
                                tools,
                            };
                            client.chat(&key, &request, &cancelled, emit);
                        }
                        Err(error) => emit(StreamEvent::Failed(error.into())),
                    }
                });
            }
            Command::PrepareTool { id, call } => {
                let root = Arc::clone(&self.root);
                self.spawn(move |_, sender| {
                    let outcome = tools::prepare(&root, &call);
                    send(sender, Msg::Tool { id, outcome });
                });
            }
            Command::RunAction { id, action } => {
                let root = Arc::clone(&self.root);
                let cancelled = Arc::clone(&self.cancelled);
                self.spawn(move |_, sender| {
                    let outcome = Outcome::Result(tools::execute(&root, action, &cancelled));
                    send(sender, Msg::Tool { id, outcome });
                });
            }
            Command::SaveChat(id, chat) => {
                if let Err(error) = store::save_chat(&id, &chat) {
                    app.notice = Some(format!("No se ha podido guardar la charla: {error}"));
                }
            }
            Command::ListChats => self.spawn(|_, sender| {
                let chats = store::list_chats()
                    .map_err(|error| format!("No se han podido leer las charlas: {error}"));
                send(sender, Msg::Chats(chats));
            }),
            Command::OpenChat(id) => {
                let result = self
                    .open_chat(&id)
                    .map_err(|error| format!("No se ha podido abrir la charla: {error}"));
                send(&self.sender, Msg::ChatOpened { id, result });
            }
            Command::DeleteChat(id) => {
                if let Err(error) = store::delete_chat(&id) {
                    app.notice = Some(format!("No se ha podido borrar la charla: {error}"));
                }
            }
            Command::SaveState(state) => {
                if let Err(error) = store::save_state(&state) {
                    app.notice = Some(format!("No se han podido guardar los ajustes: {error}"));
                }
            }
            Command::SaveUsage => {
                if let Err(error) = store::save_usage(&app.history) {
                    app.notice = Some(format!("No se han podido guardar los usos: {error}"));
                }
            }
        }
    }
}

fn require_key(provider: Provider) -> Result<String, String> {
    store::load_key(provider)?.ok_or_else(|| app::missing_key(provider))
}

fn check_key(client: &Client, provider: Provider) -> KeyStatus {
    if provider == Provider::Codex {
        // Abrirlo gasta memoria: al arrancar basta con saber si está.
        return if codex::is_installed() {
            KeyStatus::Valid(KeyInfo::default())
        } else {
            KeyStatus::Missing
        };
    }
    match store::load_key(provider) {
        Ok(Some(key)) => match client.key_info(provider, &key) {
            Ok(info) => KeyStatus::Valid(info),
            Err(error) => KeyStatus::Problem(error),
        },
        Ok(None) => KeyStatus::Missing,
        Err(error) => KeyStatus::Problem(error),
    }
}

/// Solo falla si la aplicación se está cerrando, y entonces ya da igual.
fn send(sender: &Sender<Msg>, msg: Msg) {
    let _ = sender.send(msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_draws_are_spaced_out() {
        let pause = |millis| frame_pause(Duration::from_millis(millis)).as_millis();
        assert_eq!([pause(1), pause(20), pause(500)], [50, 200, 1000]);
    }
}
