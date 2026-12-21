mod app;
mod editor;
mod openrouter;
mod store;
mod ui;

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::Duration,
};

use app::{App, Command, KeyStatus, Msg};
use openrouter::Client;
use ratatui::{
    DefaultTerminal,
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
};

/// Pausa entre redibujados mientras llega una respuesta (unos 20 por segundo).
const STREAM_FRAME: Duration = Duration::from_millis(50);

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let result = run(&mut terminal);
    ratatui::restore();
    result
}

/// Espera bloqueada a que haya algo que hacer: en reposo no consume CPU.
fn run(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let (sender, receiver) = mpsc::channel();
    let mut app = App::new(store::load_state());
    let mut worker = Worker::new(sender.clone());
    worker.run(Command::LoadModels, &mut app);
    worker.run(Command::CheckKey, &mut app);
    thread::spawn(move || read_input(&sender));

    while !app.should_quit {
        terminal.draw(|frame| ui::draw(frame, &mut app))?;
        if app.is_busy() {
            thread::sleep(STREAM_FRAME);
        }
        let Ok(first) = receiver.recv() else {
            break;
        };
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
}

impl Worker {
    fn new(sender: Sender<Msg>) -> Self {
        Self {
            client: Arc::new(Client::new()),
            sender,
            cancelled: Arc::default(),
        }
    }

    fn spawn(&self, task: impl FnOnce(&Client, &Sender<Msg>) + Send + 'static) {
        let client = Arc::clone(&self.client);
        let sender = self.sender.clone();
        thread::spawn(move || task(&client, &sender));
    }

    fn run(&mut self, command: Command, app: &mut App) {
        match command {
            Command::LoadModels => self.spawn(|client, sender| {
                send(sender, Msg::Models(client.free_models()));
            }),
            Command::CheckKey => self.spawn(|client, sender| {
                send(sender, Msg::Key(check_key(client)));
            }),
            Command::SaveKey(key) => self.spawn(move |client, sender| {
                let result = client
                    .key_info(&key)
                    .and_then(|info| store::save_key(&key).map(|()| info));
                send(sender, Msg::KeySaved(result));
            }),
            Command::DeleteKey => send(&self.sender, Msg::KeyDeleted(store::delete_key())),
            Command::Cancel => self.cancelled.store(true, Ordering::Relaxed),
            Command::Send {
                id,
                model,
                messages,
            } => {
                self.cancelled = Arc::default();
                let cancelled = Arc::clone(&self.cancelled);
                self.spawn(move |client, sender| {
                    let emit = |event| send(sender, Msg::Stream { id, event });
                    match store::load_key() {
                        Ok(Some(key)) => client.chat(&key, &model, &messages, &cancelled, emit),
                        Ok(None) => emit(openrouter::StreamEvent::Failed(
                            "Falta la clave de OpenRouter. Añádela en Ajustes (F3).".into(),
                        )),
                        Err(error) => emit(openrouter::StreamEvent::Failed(error)),
                    }
                });
            }
            Command::SaveState(state) => {
                if let Err(error) = store::save_state(&state) {
                    app.notice = Some(format!("No se han podido guardar los ajustes: {error}"));
                }
            }
        }
    }
}

fn check_key(client: &Client) -> KeyStatus {
    match store::load_key() {
        Ok(Some(key)) => match client.key_info(&key) {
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
