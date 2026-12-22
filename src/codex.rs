//! Usa la cuenta de ChatGPT a través del programa oficial Codex.
//! Brisa nunca toca la sesión: abre `codex app-server`, le pregunta y lo cierra.

use std::{
    collections::HashMap,
    env, fs,
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    provider::{Failure, KeyInfo, Message, Model, Provider, Role, StreamEvent, Usage},
    tools,
};

/// Lo que guardaban las versiones que no dejaban elegir: el recomendado.
pub const OLD_MODEL: &str = "codex-recomendado";

const CALL_TIMEOUT: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_millis(100);
/// Extras que Brisa no usa y que casi duplican los tokens de cada petición.
const DISABLED_FEATURES: [&str; 16] = [
    "plugins",
    "apps",
    "image_generation",
    "multi_agent",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "memories",
    "goals",
    "skill_search",
    "tool_suggest",
    "hooks",
    "sleep_tool",
    "view_image",
    "in_app_browser",
    "remote_plugin",
];
const CHAT_INSTRUCTIONS: &str = "Responde directamente en el idioma del usuario, sin usar \
    herramientas ni ejecutar comandos.";
const AGENT_INSTRUCTIONS: &str = "Trabaja solo en la carpeta actual. Para cambiar archivos usa \
    apply_patch. El usuario aprueba cada cambio y cada comando; si rechaza algo, no lo repitas. \
    No abras archivos con claves o contraseñas salvo que te lo pidan. Nunca \
    sobrescribas ni borres un vídeo, audio o imagen original: guarda el resultado con un nombre \
    nuevo y no uses -y en ffmpeg. Al terminar, resume \
    brevemente lo hecho en el idioma del usuario.";

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub plan: String,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub used_percent: f64,
    window_duration_mins: Option<u64>,
    resets_at: Option<u64>,
}

impl Window {
    pub fn describe(&self) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        self.describe_at(now)
    }

    fn describe_at(&self, now: u64) -> String {
        let length = self.window_duration_mins.map_or("cupo".into(), |minutes| {
            format!("cupo de {}", span(minutes))
        });
        let reset = self.resets_at.map_or(String::new(), |reset| {
            let minutes = reset.saturating_sub(now).div_ceil(60);
            format!(". Se reinicia en {}", span(minutes))
        });
        format!("Usado el {}% del {length}{reset}.", self.used_percent)
    }
}

fn span(minutes: u64) -> String {
    match minutes {
        0..60 => format!("{minutes} min"),
        60..2880 => format!("{} h", minutes.div_ceil(60)),
        _ => format!("{} días", minutes.div_ceil(1440)),
    }
}

/// Acción de Codex que espera el permiso del usuario.
#[derive(Clone, Debug, PartialEq)]
pub enum Approval {
    Run {
        command: String,
        reason: Option<String>,
    },
    Patch(Vec<FileDiff>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedModel {
    model: String,
    display_name: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FileDiff {
    pub path: String,
    kind: DiffKind,
    pub diff: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct DiffKind {
    #[serde(rename = "type")]
    name: String,
    move_path: Option<String>,
}

impl FileDiff {
    pub fn describe(&self) -> String {
        let verb = match self.kind.name.as_str() {
            "add" => "Crea",
            "delete" => "BORRA",
            _ => "Modifica",
        };
        match &self.kind.move_path {
            Some(target) => format!("{verb} y mueve {} a {target}", self.path),
            None => format!("{verb} {}", self.path),
        }
    }

    fn stays_in(&self, root: &Path) -> bool {
        let mut paths = std::iter::once(&self.path).chain(&self.kind.move_path);
        paths.all(|path| is_inside(root, path))
    }
}

/// Compara sin distinguir mayúsculas, como Windows, y excluye `.git`.
fn is_inside(root: &Path, path: &str) -> bool {
    let lower = |path: &Path| {
        let text = path
            .to_string_lossy()
            .replace(r"\\?\", "")
            .replace('/', "\\");
        PathBuf::from(text.to_lowercase())
    };
    let path = lower(&root.join(path));
    path.strip_prefix(lower(root)).is_ok_and(|relative| {
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(name) if name != ".git"))
    })
}

pub struct Request<'a> {
    pub model: &'a str,
    pub messages: &'a [Message],
    /// Carpeta en la que puede trabajar, o `None` si solo es una charla.
    pub project: Option<&'a Path>,
}

/// Motivo por el que termina una sesión antes de tiempo.
enum Stop {
    Cancelled,
    Failed(Failure),
}

impl Stop {
    fn into_message(self) -> String {
        match self {
            Stop::Failed(failure) => failure.message,
            Stop::Cancelled => String::new(),
        }
    }
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Failed(message.into())
    }
}

pub fn is_installed() -> bool {
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join("codex.exe").is_file()))
}

/// Consulta la cuenta y sus límites sin gastar cupo.
pub fn status() -> Result<KeyInfo, String> {
    let (mut session, _process) = open(&env::temp_dir())?;
    let never = AtomicBool::new(false);
    session.connect(&never).map_err(Stop::into_message)
}

/// Modelos que Codex ofrece a esta cuenta, con el recomendado primero.
pub fn models() -> Result<Vec<Model>, String> {
    let (mut session, _process) = open(&env::temp_dir())?;
    let never = AtomicBool::new(false);
    session
        .connect(&never)
        .and_then(|_| session.models(&never))
        .map_err(Stop::into_message)
}

/// Envía la conversación. `answers` recibe la decisión del usuario tras cada
/// `StreamEvent::Approval`.
pub fn chat(
    request: &Request,
    answers: &Receiver<bool>,
    cancelled: &AtomicBool,
    emit: impl Fn(StreamEvent),
) {
    let result = working_folder(request).and_then(|folder| {
        let (session, process) = open(&folder)?;
        Ok((folder, session, process))
    });
    let (folder, mut session, _process) = match result {
        Ok(parts) => parts,
        Err(error) => return emit(StreamEvent::Failed(error.into())),
    };
    if let Err(Stop::Failed(failure)) = session.run(request, &folder, answers, cancelled, &emit) {
        emit(StreamEvent::Failed(failure));
    }
}

/// En una charla normal trabaja en una carpeta vacía, para no leer el proyecto.
fn working_folder(request: &Request) -> Result<PathBuf, String> {
    if let Some(root) = request.project {
        return Ok(PathBuf::from(
            root.display().to_string().replace(r"\\?\", ""),
        ));
    }
    let folder = env::temp_dir().join("brisa-codex");
    fs::create_dir_all(&folder)
        .map_err(|error| format!("No se puede crear {}: {error}", folder.display()))?;
    Ok(folder)
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        // Al cerrarse su entrada, Codex termina solo; si no, se le obliga.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(2) {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(POLL);
        }
        tools::kill_tree(&mut self.0);
    }
}

fn open(folder: &Path) -> Result<(Session<ChildStdin>, Process), String> {
    let mut command = Command::new("codex.exe");
    command.arg("app-server");
    for feature in DISABLED_FEATURES {
        command.args(["-c", &format!("features.{feature}=false")]);
    }
    for server in configured_servers() {
        command.args(["-c", &format!("mcp_servers.{server}.enabled=false")]);
    }
    let mut child = command
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(tools::CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| format!("No se puede abrir Codex: {error}"))?;
    let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("No se puede hablar con Codex.".into());
    };
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    Ok((Session::new(input, lines), Process(child)))
}

/// Servidores MCP del usuario: se desactivan solo en esta sesión.
fn configured_servers() -> Vec<String> {
    let home = env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
        env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join(".codex"))
    });
    let config = home.and_then(|home| fs::read_to_string(home.join("config.toml")).ok());
    server_names(&config.unwrap_or_default())
}

fn server_names(config: &str) -> Vec<String> {
    let mut names: Vec<String> = config
        .lines()
        .filter_map(|line| line.trim().strip_prefix("[mcp_servers.")?.strip_suffix(']'))
        .filter(|name| {
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
        .map(str::to_owned)
        .collect();
    names.dedup();
    names
}

/// Conversación JSON por líneas con `codex app-server`.
struct Session<W> {
    writer: W,
    lines: Receiver<String>,
    next_id: u64,
}

impl<W: Write> Session<W> {
    fn new(writer: W, lines: Receiver<String>) -> Self {
        Self {
            writer,
            lines,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        writeln!(self.writer, "{message}")
            .and_then(|()| self.writer.flush())
            .map_err(|error| format!("Codex se ha cerrado: {error}"))
    }

    fn receive(&self, cancelled: &AtomicBool, deadline: Option<Instant>) -> Result<Value, Stop> {
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(Stop::Cancelled);
            }
            match self.lines.recv_timeout(POLL) {
                Ok(line) => {
                    // Ignora cualquier línea que no sea del protocolo.
                    if let Ok(message) = serde_json::from_str(&line) {
                        return Ok(message);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if deadline.is_some_and(|deadline| Instant::now() > deadline) {
                        return Err(String::from("Codex ha tardado demasiado en responder.").into());
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(String::from("Codex se ha cerrado sin terminar.").into());
                }
            }
        }
    }

    fn call(&mut self, method: &str, params: Value, cancelled: &AtomicBool) -> Result<Value, Stop> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({ "id": id, "method": method, "params": params }))?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            let mut message = self.receive(cancelled, Some(deadline))?;
            if message["method"].is_string() {
                self.refuse_unknown(&message)?;
            } else if message["id"] == id {
                if let Some(error) = message["error"]["message"].as_str() {
                    return Err(format!("Codex: {error}").into());
                }
                return Ok(message["result"].take());
            }
        }
    }

    /// Codex espera respuesta a sus peticiones, aunque Brisa no las admita.
    fn refuse_unknown(&mut self, message: &Value) -> Result<(), String> {
        if message["id"].is_null() {
            return Ok(());
        }
        let error = json!({ "code": -32601, "message": "No disponible en Brisa" });
        self.send(&json!({ "id": message["id"], "error": error }))
    }

    /// Inicia la sesión y comprueba que usarla no puede costar dinero.
    fn connect(&mut self, cancelled: &AtomicBool) -> Result<KeyInfo, Stop> {
        let client = json!({
            "name": "brisa", "title": "Brisa", "version": env!("CARGO_PKG_VERSION")
        });
        self.call("initialize", json!({ "clientInfo": client }), cancelled)?;
        self.send(&json!({ "method": "initialized" }))?;
        let account = self.call("account/read", json!({}), cancelled)?;
        match account["account"]["type"].as_str() {
            Some("chatgpt") => {}
            None => {
                return Err(String::from(
                    "Codex no tiene sesión iniciada. Ejecuta `codex login` en una terminal.",
                )
                .into());
            }
            Some(_) => {
                return Err(String::from(
                    "Bloqueado: Codex usa una clave de pago, no tu cuenta de ChatGPT.",
                )
                .into());
            }
        }
        self.limits(cancelled)
    }

    fn limits(&mut self, cancelled: &AtomicBool) -> Result<KeyInfo, Stop> {
        let result = self.call("account/rateLimits/read", Value::Null, cancelled)?;
        let limits = &result["rateLimits"];
        if limits["credits"]["hasCredits"] == true || limits["credits"]["unlimited"] == true {
            return Err(String::from(
                "Bloqueado: tu cuenta tiene créditos de Codex y podrían gastarse.",
            )
            .into());
        }
        let window = |name: &str| Window::deserialize(&limits[name]).ok();
        let windows = ["primary", "secondary"].into_iter().filter_map(window);
        Ok(KeyInfo {
            codex: Some(Limits {
                plan: limits["planType"].as_str().unwrap_or("desconocido").into(),
                windows: windows.collect(),
            }),
            ..KeyInfo::default()
        })
    }

    fn models(&mut self, cancelled: &AtomicBool) -> Result<Vec<Model>, Stop> {
        let mut result = self.call("model/list", json!({}), cancelled)?;
        let listed = Vec::<ListedModel>::deserialize(result["data"].take())
            .map_err(|error| format!("Respuesta inesperada de Codex: {error}"))?;
        let mut listed: Vec<_> = listed.into_iter().filter(|model| !model.hidden).collect();
        listed.sort_by_key(|model| !model.is_default);
        if listed.is_empty() {
            return Err(String::from("Codex no ofrece ningún modelo a esta cuenta.").into());
        }
        let models = listed.into_iter().map(|model| Model {
            provider: Provider::Codex,
            id: model.model,
            name: model.display_name,
            context: None,
        });
        Ok(models.collect())
    }

    fn run(
        &mut self,
        request: &Request,
        folder: &Path,
        answers: &Receiver<bool>,
        cancelled: &AtomicBool,
        emit: &impl Fn(StreamEvent),
    ) -> Result<(), Stop> {
        let info = self.connect(cancelled)?;
        emit(StreamEvent::Account(info));
        let models = self.models(cancelled)?;
        let wanted = models.iter().find(|model| model.id == request.model);
        let model = match wanted {
            Some(model) => model.id.clone(),
            None if request.model == OLD_MODEL => models[0].id.clone(),
            None => {
                emit(StreamEvent::Models(models));
                return Err(
                    String::from("Codex ya no ofrece ese modelo. Elige otro con /model.").into(),
                );
            }
        };
        emit(StreamEvent::Models(models));

        let is_agent = request.project.is_some();
        let (sandbox, instructions) = if is_agent {
            ("workspace-write", AGENT_INSTRUCTIONS)
        } else {
            ("read-only", CHAT_INSTRUCTIONS)
        };
        let thread = json!({
            "model": model,
            "cwd": folder,
            "sandbox": sandbox,
            "approvalPolicy": "untrusted",
            "approvalsReviewer": "user",
            "ephemeral": true,
            "developerInstructions": instructions
        });
        let started = self.call("thread/start", thread, cancelled)?;
        // Si una configuración impusiera otra cosa, no habría permisos.
        if started["approvalPolicy"] != "untrusted" || started["approvalsReviewer"] != "user" {
            return Err(String::from(
                "Bloqueado: la configuración de Codex no deja que Brisa te pida permiso.",
            )
            .into());
        }
        let input = json!([{
            "type": "text", "text": prompt(request.messages), "text_elements": []
        }]);
        let turn = json!({ "threadId": started["thread"]["id"], "input": input });
        self.call("turn/start", turn, cancelled)?;
        emit(StreamEvent::Accepted);

        let mut turn = Turn::default();
        let result = self.follow(&mut turn, request, answers, cancelled, emit);
        if turn.tokens > 0 {
            emit(StreamEvent::Usage(Usage::tokens(turn.tokens)));
        }
        result?;
        // El uso actualizado es útil, pero no merece estropear la respuesta.
        if let Ok(info) = self.limits(cancelled) {
            emit(StreamEvent::Account(info));
        }
        emit(StreamEvent::Done { truncated: false });
        Ok(())
    }

    fn follow(
        &mut self,
        turn: &mut Turn,
        request: &Request,
        answers: &Receiver<bool>,
        cancelled: &AtomicBool,
        emit: &impl Fn(StreamEvent),
    ) -> Result<(), Stop> {
        loop {
            let message = self.receive(cancelled, None)?;
            let params = &message["params"];
            match message["method"].as_str().unwrap_or_default() {
                "item/agentMessage/delta" => {
                    if let Some(text) = params["delta"].as_str() {
                        turn.write(text, emit);
                    }
                }
                "item/started" => turn.item_started(&params["item"], emit),
                "item/completed" => turn.item_completed(&params["item"], emit),
                "thread/tokenUsage/updated" => {
                    let total = &params["tokenUsage"]["total"]["totalTokens"];
                    turn.tokens = total.as_u64().unwrap_or(turn.tokens);
                }
                "turn/completed" => {
                    let error = params["turn"]["error"]["message"].as_str();
                    return match params["turn"]["status"].as_str() {
                        Some("completed") => Ok(()),
                        _ => Err(Stop::Failed(Failure {
                            message: format!(
                                "Codex: {}",
                                error.unwrap_or("respuesta interrumpida")
                            ),
                            try_another: true,
                        })),
                    };
                }
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    let accepted = match request.project {
                        None => false,
                        Some(root) => match turn.review(root, params) {
                            Review::Allow => true,
                            Review::Refuse => false,
                            Review::Ask(approval) => {
                                answers.try_iter().for_each(drop);
                                emit(StreamEvent::Approval(approval));
                                wait_for_answer(answers, cancelled)?
                            }
                        },
                    };
                    let decision = if accepted { "accept" } else { "decline" };
                    let result = json!({ "decision": decision });
                    self.send(&json!({ "id": message["id"], "result": result }))?;
                }
                _ => self.refuse_unknown(&message)?,
            }
        }
    }
}

fn wait_for_answer(answers: &Receiver<bool>, cancelled: &AtomicBool) -> Result<bool, Stop> {
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Stop::Cancelled);
        }
        match answers.recv_timeout(POLL) {
            Ok(answer) => return Ok(answer),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Stop::Cancelled),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Review {
    Allow,
    Refuse,
    Ask(Approval),
}

#[derive(Default)]
struct Turn {
    has_text: bool,
    tokens: u64,
    /// Cambios anunciados, por identificador, para mostrarlos al pedir permiso.
    patches: HashMap<String, Vec<FileDiff>>,
}

impl Turn {
    fn write(&mut self, text: &str, emit: &impl Fn(StreamEvent)) {
        self.has_text = true;
        emit(StreamEvent::Text(text.to_owned()));
    }

    fn separate(&mut self, emit: &impl Fn(StreamEvent)) {
        if self.has_text {
            emit(StreamEvent::Text("\n\n".into()));
        }
    }

    fn item_started(&mut self, item: &Value, emit: &impl Fn(StreamEvent)) {
        match item["type"].as_str() {
            Some("agentMessage") => self.separate(emit),
            Some("fileChange") => {
                if let (Some(id), Ok(changes)) = (
                    item["id"].as_str(),
                    Vec::<FileDiff>::deserialize(&item["changes"]),
                ) {
                    self.patches.insert(id.to_owned(), changes);
                }
            }
            _ => emit(StreamEvent::Thinking),
        }
    }

    /// Deja constancia de todo lo que Codex ha hecho, aunque no pidiera permiso.
    fn item_completed(&mut self, item: &Value, emit: &impl Fn(StreamEvent)) {
        let outcome = match item["status"].as_str() {
            Some("completed") => "hecho",
            Some("declined") => "rechazado",
            _ => "ha fallado",
        };
        let action = match item["type"].as_str() {
            Some("commandExecution") => short_command(item),
            Some("fileChange") => {
                let changes = Vec::<FileDiff>::deserialize(&item["changes"]).unwrap_or_default();
                let names: Vec<_> = changes.iter().map(FileDiff::describe).collect();
                names.join(", ")
            }
            _ => return,
        };
        self.separate(emit);
        self.write(&format!("→ {action} ({outcome})"), emit);
    }

    /// Permite leer y listar dentro del proyecto, igual que el agente propio.
    fn review(&self, root: &Path, params: &Value) -> Review {
        let item = params["itemId"].as_str().unwrap_or_default();
        if let Some(changes) = self.patches.get(item) {
            let allowed = !changes.is_empty() && changes.iter().all(|change| change.stays_in(root));
            return if allowed {
                Review::Ask(Approval::Patch(changes.clone()))
            } else {
                Review::Refuse
            };
        }
        let Some(command) = params["command"].as_str() else {
            return Review::Refuse;
        };
        if params["kind"].as_str().unwrap_or("command") != "command" {
            return Review::Refuse;
        }
        let reason = params["reason"].as_str().map(str::to_owned);
        let actions = params["commandActions"].as_array();
        let only_reads = actions.is_some_and(|actions| {
            !actions.is_empty() && actions.iter().all(|action| is_plain_read(root, action))
        });
        // Un motivo suele indicar que pide más acceso del habitual.
        if only_reads && reason.is_none() {
            return Review::Allow;
        }
        Review::Ask(Approval::Run {
            command: command.to_owned(),
            reason,
        })
    }
}

fn is_plain_read(root: &Path, action: &Value) -> bool {
    let path = action["path"].as_str();
    match action["type"].as_str() {
        Some("read") => path.is_some_and(|path| is_inside(root, path) && !tools::is_secret(path)),
        Some("listFiles") => path.is_none_or(|path| is_inside(root, path)),
        _ => false,
    }
}

/// Comando sin la parte de `powershell.exe -Command`, para el resumen.
fn short_command(item: &Value) -> String {
    let actions = item["commandActions"].as_array().into_iter().flatten();
    let commands: Vec<_> = actions.filter_map(|a| a["command"].as_str()).collect();
    if commands.is_empty() {
        item["command"].as_str().unwrap_or("comando").to_owned()
    } else {
        commands.join("; ")
    }
}

/// Cada pregunta abre una sesión nueva, así que incluye la charla anterior.
fn prompt(messages: &[Message]) -> String {
    let mut messages: Vec<&Message> = messages
        .iter()
        .filter(|message| message.role != Role::System && !message.content.is_empty())
        .collect();
    let question = match messages.last() {
        Some(last) if last.role == Role::User => last.content.clone(),
        _ => "Continúa con la tarea donde se quedó.".into(),
    };
    if messages.last().is_some_and(|last| last.role == Role::User) {
        messages.pop();
    }
    if messages.is_empty() {
        return question;
    }
    let mut text = String::from("Conversación anterior, solo como contexto:\n");
    for message in messages {
        let author = match message.role {
            Role::User => "Usuario",
            Role::Tool => "Resultado de herramienta",
            _ => "IA",
        };
        text.push_str(&format!("\n[{author}]\n{}\n", message.content));
    }
    text.push_str(&format!("\nMensaje actual del usuario:\n{question}"));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const ROOT: &str = r"\\?\C:\Proyecto";

    /// Ejecuta una sesión con las líneas que mandaría Codex.
    fn run(lines: &[Value], agent: bool, answer: bool) -> (Vec<StreamEvent>, Vec<Value>, bool) {
        run_model(OLD_MODEL, lines, agent, answer)
    }

    fn run_model(
        model: &str,
        lines: &[Value],
        agent: bool,
        answer: bool,
    ) -> (Vec<StreamEvent>, Vec<Value>, bool) {
        let (sender, receiver) = mpsc::channel();
        for line in lines {
            sender.send(line.to_string()).unwrap();
        }
        drop(sender);
        let (answers, decisions) = mpsc::channel();
        let events = RefCell::new(Vec::new());
        let mut session = Session::new(Vec::new(), receiver);
        let messages = [Message::new(Role::User, "hola".into())];
        let request = Request {
            model,
            messages: &messages,
            project: agent.then_some(Path::new(ROOT)),
        };
        let emit = |event| {
            if matches!(event, StreamEvent::Approval(_)) {
                answers.send(answer).unwrap();
            }
            events.borrow_mut().push(event);
        };
        let cancelled = AtomicBool::new(false);
        let result = session.run(&request, Path::new(ROOT), &decisions, &cancelled, &emit);
        let sent = String::from_utf8(session.writer).unwrap();
        let sent = sent.lines().map(|l| serde_json::from_str(l).unwrap());
        (events.into_inner(), sent.collect(), result.is_ok())
    }

    fn limits(id: u64, has_credits: bool) -> Value {
        json!({"id": id, "result": {"rateLimits": {
            "planType": "free",
            "primary": {"usedPercent": 10, "windowDurationMins": 43200, "resetsAt": 1},
            "secondary": null,
            "credits": {"hasCredits": has_credits, "unlimited": false}
        }}})
    }

    fn opening() -> Vec<Value> {
        vec![
            json!({"id": 1, "result": {}}),
            json!({"id": 2, "result": {"account": {"type": "chatgpt"}}}),
            limits(3, false),
            json!({"id": 4, "result": {"data": [
                {"model": "otro", "displayName": "Otro", "isDefault": false},
                {"model": "oculto", "displayName": "Oculto", "hidden": true},
                {"model": "bueno", "displayName": "Bueno", "isDefault": true}
            ]}}),
            json!({"id": 5, "result": {
                "thread": {"id": "t"}, "approvalPolicy": "untrusted", "approvalsReviewer": "user"
            }}),
            json!({"id": 6, "result": {}}),
        ]
    }

    fn with(more: Vec<Value>) -> Vec<Value> {
        let mut lines = opening();
        lines.extend(more);
        lines
            .push(json!({"method": "turn/completed", "params": {"turn": {"status": "completed"}}}));
        lines.push(limits(7, false));
        lines
    }

    fn decision(sent: &[Value], id: u64) -> &Value {
        let answer = sent
            .iter()
            .find(|m| m["id"] == id && m["result"].is_object());
        &answer.expect("sin respuesta")["result"]["decision"]
    }

    fn command_request(action: Value) -> Value {
        json!({"id": 90, "method": "item/commandExecution/requestApproval", "params": {
            "kind": "command", "itemId": "c", "command": "powershell X", "commandActions": [action]
        }})
    }

    #[test]
    fn answers_a_question_with_the_recommended_model() {
        let (events, sent, ok) = run(
            &with(vec![
                json!({"method": "item/agentMessage/delta", "params": {"delta": "¡Hola!"}}),
                json!({"method": "thread/tokenUsage/updated",
                    "params": {"tokenUsage": {"total": {"totalTokens": 9}}}}),
            ]),
            false,
            true,
        );
        assert!(ok);
        assert!(events.contains(&StreamEvent::Text("¡Hola!".into())));
        assert!(events.contains(&StreamEvent::Usage(Usage::tokens(9))));
        assert_eq!(events.last(), Some(&StreamEvent::Done { truncated: false }));
        let thread = sent.iter().find(|m| m["method"] == "thread/start").unwrap();
        assert_eq!(thread["params"]["model"], "bueno");
        assert_eq!(thread["params"]["sandbox"], "read-only");
    }

    #[test]
    fn uses_the_chosen_model_and_lists_the_recommended_first() {
        let (events, sent, ok) = run_model("otro", &with(vec![]), false, true);
        assert!(ok);
        let thread = sent.iter().find(|m| m["method"] == "thread/start").unwrap();
        assert_eq!(thread["params"]["model"], "otro");
        let models = events.iter().find_map(|event| match event {
            StreamEvent::Models(models) => Some(models),
            _ => None,
        });
        let names: Vec<_> = models.unwrap().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Bueno", "Otro"]);

        let (_, sent, ok) = run_model("retirado", &with(vec![]), false, true);
        assert!(!ok && !sent.iter().any(|m| m["method"] == "thread/start"));
    }

    #[test]
    fn never_starts_when_it_could_cost_money() {
        let mut api_key = opening();
        api_key[1] = json!({"id": 2, "result": {"account": {"type": "apiKey"}}});
        let mut credits = opening();
        credits[2] = limits(3, true);
        let mut automatic = opening();
        automatic[4]["result"]["approvalPolicy"] = "never".into();
        for lines in [api_key, credits, automatic] {
            let (_, sent, ok) = run(&lines, true, true);
            assert!(!ok);
            assert!(!sent.iter().any(|m| m["method"] == "turn/start"));
        }
    }

    #[test]
    fn commands_need_the_users_answer() {
        let request = command_request(json!({"type": "unknown", "command": "X"}));
        for (answer, expected) in [(true, "accept"), (false, "decline")] {
            let (events, sent, _) = run(&with(vec![request.clone()]), true, answer);
            assert!(events.iter().any(|e| matches!(e, StreamEvent::Approval(_))));
            assert_eq!(decision(&sent, 90), expected);
        }
        // En una charla normal se rechaza sin preguntar.
        let (events, sent, _) = run(&with(vec![request]), false, true);
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Approval(_))));
        assert_eq!(decision(&sent, 90), "decline");
    }

    #[test]
    fn only_harmless_reads_skip_the_question() {
        for (path, asks) in [
            (r"C:\proyecto\src\a.rs", false),
            (r"C:\Proyecto\.env", true),
            (r"C:\Otro\a.rs", true),
            (r"C:\Proyecto\..\Otro\a.rs", true),
        ] {
            let request = command_request(json!({"type": "read", "command": "X", "path": path}));
            let (events, _, _) = run(&with(vec![request]), true, false);
            let asked = events.iter().any(|e| matches!(e, StreamEvent::Approval(_)));
            assert_eq!(asked, asks, "{path}");
        }
    }

    #[test]
    fn patches_show_the_changes_and_stay_in_the_project() {
        for (path, asks) in [
            (r"C:\Proyecto\a.txt", true),
            (r"C:\Otro\a.txt", false),
            (r"C:\Proyecto\.git\config", false),
        ] {
            let changes = json!([{"path": path, "kind": {"type": "update", "move_path": null}, "diff": "-a\n+b"}]);
            let item = json!({"type": "fileChange", "id": "f", "changes": changes});
            let lines = with(vec![
                json!({"method": "item/started", "params": {"item": item}}),
                json!({"id": 91, "method": "item/fileChange/requestApproval", "params": {"itemId": "f"}}),
            ]);
            let (events, sent, _) = run(&lines, true, true);
            let asked = events.iter().any(
                |e| matches!(e, StreamEvent::Approval(Approval::Patch(c)) if c[0].diff == "-a\n+b"),
            );
            assert_eq!(asked, asks, "{path}");
            let expected = if asks { "accept" } else { "decline" };
            assert_eq!(decision(&sent, 91), expected);
        }
    }

    #[test]
    fn unknown_requests_are_refused_and_a_sudden_close_is_an_error() {
        let mut lines = opening();
        lines.push(json!({"id": 92, "method": "algo/nuevo", "params": {}}));
        let (_, sent, ok) = run(&lines, true, true);
        assert!(!ok);
        assert!(sent.iter().any(|m| m["id"] == 92 && m["error"].is_object()));
    }

    #[test]
    fn prompt_keeps_the_previous_conversation() {
        let message = |role, text: &str| Message::new(role, text.into());
        let messages = [
            message(Role::System, "sistema"),
            message(Role::User, "uno"),
            message(Role::Assistant, "dos"),
            message(Role::User, "tres"),
        ];
        assert_eq!(prompt(&messages[..2]), "uno");
        let text = prompt(&messages);
        assert!(text.contains("[Usuario]\nuno") && text.contains("[IA]\ndos"));
        assert!(text.ends_with("tres") && !text.contains("sistema"));
    }

    #[test]
    fn describes_limits_and_reads_server_names() {
        let window = Window {
            used_percent: 10.0,
            window_duration_mins: Some(43_200),
            resets_at: Some(7_200),
        };
        assert_eq!(
            window.describe_at(0),
            "Usado el 10% del cupo de 30 días. Se reinicia en 2 h."
        );
        let config = "[mcp_servers.uno]\nx=1\n[mcp_servers.uno.env]\n[otra]\n[mcp_servers.\"a b\"]";
        assert_eq!(server_names(config), ["uno"]);
    }
}
