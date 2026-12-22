mod app;
mod bridge;
mod editor;
mod files;
mod provider;
mod store;
mod tools;
mod ui;
mod usage;

use std::{
    env, io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use app::{App, Command, KeyStatus, Msg};
use provider::{ChatRequest, Client, KeyInfo, Provider, StreamEvent};
use ratatui::{
    DefaultTerminal,
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
};
use tools::Outcome;

/// Pausa entre redibujados mientras llega una respuesta (unos 20 por segundo).
const STREAM_FRAME: Duration = Duration::from_millis(50);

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

/// Espera bloqueada a que haya algo que hacer: en reposo no consume CPU.
fn run(terminal: &mut DefaultTerminal, root: PathBuf) -> io::Result<()> {
    let (sender, receiver) = mpsc::channel();
    let mut app = App::new(store::load_state(), store::load_usage());
    app.project = root.display().to_string().replace(r"\\?\", "");
    let mut worker = Worker::new(sender.clone(), root);
    for provider in Provider::ALL {
        worker.run(Command::CheckKey(provider), &mut app);
    }
    thread::spawn(move || read_input(&sender));

    while !app.should_quit {
        terminal.draw(|frame| ui::draw(frame, &mut app))?;
        if app.is_busy() {
            thread::sleep(STREAM_FRAME);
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
    root: Arc<PathBuf>,
}

impl Worker {
    fn new(sender: Sender<Msg>, root: PathBuf) -> Self {
        Self {
            client: Arc::new(Client::new()),
            sender,
            cancelled: Arc::default(),
            root: Arc::new(root),
        }
    }

    fn spawn(&self, task: impl FnOnce(&Client, &Sender<Msg>) + Send + 'static) {
        let client = Arc::clone(&self.client);
        let sender = self.sender.clone();
        thread::spawn(move || task(&client, &sender));
    }

    fn run(&mut self, command: Command, app: &mut App) {
        match command {
            Command::LoadModels(provider) => self.spawn(move |client, sender| {
                let models =
                    require_key(provider).and_then(|key| client.free_models(provider, &key));
                send(sender, Msg::Models(provider, models));
            }),
            Command::CheckKey(provider) => self.spawn(move |client, sender| {
                send(sender, Msg::Key(provider, check_key(client, provider)));
            }),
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
            Command::SaveState(state) => {
                if let Err(error) = store::save_state(&state) {
                    app.notice = Some(format!("No se han podido guardar los ajustes: {error}"));
                }
            }
            Command::BridgeSend(site, question) => {
                let root = Arc::clone(&self.root);
                self.spawn(move |_, sender| {
                    let result = bridge::build_prompt(&root, &question)
                        .and_then(|prompt| {
                            let mut clipboard =
                                arboard::Clipboard::new().map_err(clipboard_error)?;
                            clipboard.set_text(prompt).map_err(clipboard_error)
                        })
                        .and_then(|()| open_browser(site.url()));
                    send(sender, Msg::BridgeSent(site, result));
                });
            }
            Command::BridgeRead => {
                let root = Arc::clone(&self.root);
                self.spawn(move |_, sender| {
                    let reply = arboard::Clipboard::new()
                        .and_then(|mut clipboard| clipboard.get_text())
                        .map_err(clipboard_error)
                        .and_then(|text| bridge::read_reply(&root, &text));
                    send(sender, Msg::BridgeReply(reply));
                });
            }
            Command::BridgeApply(changes) => self.spawn(move |_, sender| {
                let result = files::apply(&changes).map(|()| changes.len());
                send(sender, Msg::BridgeApplied(result));
            }),
            Command::SaveUsage => {
                if let Err(error) = store::save_usage(&app.history) {
                    app.notice = Some(format!("No se han podido guardar los usos: {error}"));
                }
            }
        }
    }
}

fn clipboard_error(error: arboard::Error) -> String {
    match error {
        arboard::Error::ContentNotAvailable => {
            "El portapapeles no tiene texto. Copia antes la respuesta.".into()
        }
        error => format!("No se puede usar el portapapeles: {error}"),
    }
}

fn open_browser(url: &str) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(url)
        .spawn()
        .map(drop)
        .map_err(|error| format!("Copiado, pero no se ha podido abrir {url}: {error}"))
}

fn require_key(provider: Provider) -> Result<String, String> {
    store::load_key(provider)?.ok_or_else(|| app::missing_key(provider))
}

fn check_key(client: &Client, provider: Provider) -> KeyStatus {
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
