//! Cliente de los proveedores de IA, limitado a modelos gratuitos.

use std::{
    io::{BufRead, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned, de::IgnoredAny};
use serde_json::{Map, Value, json};
use ureq::{
    Agent, Body,
    http::Response,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

/// Los modelos gratuitos pueden tardar en arrancar, pero no indefinidamente.
use crate::codex;

const FIRST_RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    OpenRouter,
    Nvidia,
    Groq,
    /// Cuenta de ChatGPT, a través del programa Codex.
    Codex,
}

impl Provider {
    pub const ALL: [Provider; 4] = [
        Provider::OpenRouter,
        Provider::Nvidia,
        Provider::Groq,
        Provider::Codex,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::OpenRouter => "OpenRouter",
            Provider::Nvidia => "NVIDIA",
            Provider::Groq => "Groq",
            Provider::Codex => "Codex",
        }
    }

    /// Nombre con el que se guardan la clave en Windows y los usos.
    pub fn key_name(self) -> &'static str {
        match self {
            Provider::OpenRouter => "openrouter",
            Provider::Nvidia => "nvidia",
            Provider::Groq => "groq",
            Provider::Codex => "codex",
        }
    }

    pub fn key_url(self) -> &'static str {
        match self {
            Provider::OpenRouter => "openrouter.ai/keys",
            Provider::Nvidia => "build.nvidia.com",
            Provider::Groq => "console.groq.com/keys",
            Provider::Codex => "openai.com/codex",
        }
    }

    fn base_url(self) -> &'static str {
        match self {
            Provider::OpenRouter => "https://openrouter.ai/api/v1",
            Provider::Nvidia => "https://integrate.api.nvidia.com/v1",
            Provider::Groq => "https://api.groq.com/openai/v1",
            // No usa HTTP: ver el módulo `codex`.
            Provider::Codex => "",
        }
    }

    /// NVIDIA y Groq no publican el precio en su catálogo: solo se admiten
    /// estos modelos, revisados a mano, y el primero es el predeterminado.
    fn allowed(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Provider::OpenRouter | Provider::Codex => &[],
            Provider::Nvidia => &[
                ("qwen/qwen4-35b-a3b", "Qwen4 35B"),
                ("moonshotai/kimi-k3.1-pro", "Kimi K3.1 Pro"),
                ("z-ai/glm-5.3-flash", "GLM 5.3 Flash"),
                ("minimaxai/minimax-m3.1-flash", "MiniMax M3.1 Flash"),
            ],
            Provider::Groq => &[
                ("qwen/qwen3.8-27b", "Qwen 3.8 27B"),
                ("openai/gpt-oss-120b", "GPT-OSS 120B"),
                ("openai/gpt-oss-20b", "GPT-OSS 20B"),
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub provider: Provider,
    pub id: String,
    pub name: String,
    pub context: Option<u64>,
}

/// Modelo tal como lo describe el catálogo de OpenRouter.
#[derive(Deserialize)]
struct PricedModel {
    id: String,
    name: String,
    context_length: Option<u64>,
    #[serde(default)]
    pricing: Map<String, Value>,
}

/// Modelo tal como lo describen NVIDIA y Groq.
#[derive(Deserialize)]
struct ListedModel {
    id: String,
    context_window: Option<u64>,
}

impl PricedModel {
    /// Los alias (`~autor/modelo-latest`) se excluyen porque pueden pasar a
    /// apuntar a otro modelo sin avisar.
    fn is_free(&self) -> bool {
        has_free_id(&self.id) && is_zero_pricing(&self.pricing)
    }
}

fn has_free_id(id: &str) -> bool {
    id.ends_with(":free") && !id.starts_with('~')
}

/// Solo es gratis si constan los precios de entrada y salida y todos los
/// valores son exactamente cero. Cualquier dato desconocido cuenta como pago.
fn is_zero_pricing(pricing: &Map<String, Value>) -> bool {
    let is_zero = |value: &Value| match value {
        Value::String(text) => text.parse::<f64>() == Ok(0.0),
        Value::Number(number) => number.as_f64() == Some(0.0),
        _ => false,
    };
    pricing.contains_key("prompt")
        && pricing.contains_key("completion")
        && pricing.values().all(is_zero)
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DailyRequests {
    pub used: u64,
    pub limit: u64,
    pub remaining: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct KeyInfo {
    #[serde(default)]
    pub usage: f64,
    #[serde(default)]
    pub limit: Option<f64>,
    #[serde(default)]
    pub free_model_daily_requests: Option<DailyRequests>,
    #[serde(skip)]
    pub codex: Option<codex::Limits>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ToolKind {
    Function,
}

/// Petición de la IA para usar una herramienta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    kind: ToolKind,
    pub function: Function,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Function {
    pub name: String,
    /// Objeto JSON en forma de texto; siempre válido.
    pub arguments: String,
}

impl ToolCall {
    pub fn new(id: &str, name: &str, arguments: &str) -> Self {
        let is_object = serde_json::from_str::<Map<String, Value>>(arguments).is_ok();
        Self {
            id: id.into(),
            kind: ToolKind::Function,
            function: Function {
                name: name.into(),
                arguments: if is_object { arguments } else { "{}" }.into(),
            },
        }
    }
}

/// Uso de herramientas en una petición.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolUse {
    /// No se mencionan.
    None,
    /// La conversación ya las contiene, pero no se pueden usar más.
    Forbidden,
    Allowed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Petición a la que responde un mensaje de tipo `Tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl Message {
    pub fn new(role: Role, content: String) -> Self {
        Self {
            role,
            content,
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub total_tokens: u64,
    pub cost: Option<f64>,
    #[serde(default)]
    cost_details: Option<CostDetails>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct CostDetails {
    upstream_inference_cost: Option<f64>,
}

impl Usage {
    pub fn tokens(total_tokens: u64) -> Self {
        Self {
            total_tokens,
            ..Self::default()
        }
    }

    /// Coste cobrado por OpenRouter o por el proveedor final.
    pub fn charged(&self) -> f64 {
        let upstream = self
            .cost_details
            .as_ref()
            .and_then(|details| details.upstream_inference_cost);
        self.cost.unwrap_or(0.0).max(upstream.unwrap_or(0.0))
    }
}

/// Peticiones diarias que Groq comunica en cada respuesta.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub limit: u64,
    pub remaining: u64,
    pub reset: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    /// Otro modelo o proveedor podría responder ahora mismo.
    pub try_another: bool,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            try_another: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamEvent {
    /// El proveedor ha aceptado la petición.
    Accepted,
    Limits(Limits),
    Thinking,
    Text(String),
    Usage(Usage),
    ToolCalls(Vec<ToolCall>),
    /// Codex espera permiso para una acción.
    Approval(codex::Approval),
    /// Estado actualizado de la cuenta de Codex.
    Account(KeyInfo),
    Done {
        truncated: bool,
    },
    Failed(Failure),
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

#[derive(Deserialize)]
struct Endpoints {
    endpoints: Vec<Endpoint>,
}

#[derive(Deserialize)]
struct Endpoint {
    #[serde(default)]
    pricing: Map<String, Value>,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<Usage>,
    x_groq: Option<GroqExtra>,
    error: Option<ApiError>,
}

#[derive(Deserialize)]
struct GroqExtra {
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct Delta {
    content: Option<String>,
    reasoning: Option<String>,
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolCallDelta>>,
}

/// Trozo de una petición de herramienta: los argumentos llegan por partes.
#[derive(Deserialize)]
struct ToolCallDelta {
    index: Option<usize>,
    id: Option<String>,
    function: Option<FunctionDelta>,
}

#[derive(Default, Deserialize)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: ApiError,
    /// NVIDIA describe algunos errores aquí.
    #[serde(default)]
    detail: String,
}

#[derive(Default, Deserialize)]
struct ApiError {
    #[serde(default)]
    code: Value,
    #[serde(default)]
    message: String,
    #[serde(default)]
    metadata: Value,
}

impl ApiError {
    /// El fallo viene del proveedor del modelo, no de los límites de la cuenta.
    fn is_from_provider(&self) -> bool {
        self.metadata["provider_name"].is_string() || self.message == "Provider returned error"
    }
}

pub struct ChatRequest<'a> {
    pub provider: Provider,
    pub model: &'a str,
    pub messages: &'a [Message],
    pub tools: ToolUse,
}

pub struct Client {
    agent: Agent,
    /// Sustituye al servidor real en las pruebas.
    base_url: Option<String>,
}

impl Client {
    pub fn new() -> Self {
        Self::with_base_url(None)
    }

    fn with_base_url(base_url: Option<String>) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            // La clave no debe acabar en otro servidor.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .build()
            .into();
        Self { agent, base_url }
    }

    fn url(&self, provider: Provider, path: &str) -> String {
        let base = self.base_url.as_deref().unwrap_or(provider.base_url());
        format!("{base}{path}")
    }

    fn get<T: DeserializeOwned>(
        &self,
        provider: Provider,
        path: &str,
        key: Option<&str>,
    ) -> Result<T, String> {
        let mut request = self
            .agent
            .get(self.url(provider, path))
            .config()
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        if let Some(key) = key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let response = request.call().map_err(|e| network_error(provider, &e))?;
        let response = check_status(provider, response).map_err(|failure| failure.message)?;
        let reader = BufReader::new(response.into_body().into_reader());
        let envelope: Envelope<T> =
            serde_json::from_reader(reader).map_err(|error| unexpected(provider, &error))?;
        Ok(envelope.data)
    }

    pub fn free_models(&self, provider: Provider, key: &str) -> Result<Vec<Model>, String> {
        if provider == Provider::OpenRouter {
            let models: Vec<PricedModel> = self.get(provider, "/models", None)?;
            return Ok(models
                .into_iter()
                .filter(PricedModel::is_free)
                .map(|model| Model {
                    provider,
                    id: model.id,
                    name: model.name,
                    context: model.context_length,
                })
                .collect());
        }
        if provider == Provider::Codex {
            return Ok(vec![Model {
                provider,
                id: codex::MODEL.into(),
                name: "Modelo recomendado (tu cuenta de ChatGPT)".into(),
                context: None,
            }]);
        }
        let listed: Vec<ListedModel> = self.get(provider, "/models", Some(key))?;
        let models = provider.allowed().iter().filter_map(|(id, name)| {
            let found = listed.iter().find(|model| model.id == *id)?;
            Some(Model {
                provider,
                id: (*id).into(),
                name: (*name).into(),
                context: found.context_window,
            })
        });
        Ok(models.collect())
    }

    /// Comprueba una clave ya guardada sin gastar peticiones.
    pub fn key_info(&self, provider: Provider, key: &str) -> Result<KeyInfo, String> {
        match provider {
            Provider::OpenRouter => self.get(provider, "/key", Some(key)),
            Provider::Groq => {
                let _: IgnoredAny = self.get(provider, "/models", Some(key))?;
                Ok(KeyInfo::default())
            }
            // Su catálogo es público, así que no sirve para validar la clave.
            Provider::Nvidia | Provider::Codex => Ok(KeyInfo::default()),
        }
    }

    /// Comprueba una clave nueva. Con NVIDIA requiere una petición mínima.
    pub fn validate_new_key(&self, provider: Provider, key: &str) -> Result<KeyInfo, String> {
        if provider != Provider::Nvidia {
            return self.key_info(provider, key);
        }
        let response = self
            .agent
            .post(self.url(provider, "/chat/completions"))
            .config()
            .timeout_global(Some(Duration::from_secs(45)))
            .build()
            .header("Authorization", format!("Bearer {key}"))
            .send_json(json!({
                "model": provider.allowed()[0].0,
                "messages": [{ "role": "user", "content": "hola" }],
                "max_tokens": 1
            }))
            .map_err(|error| network_error(provider, &error))?;
        // Otros errores, como la saturación, no dicen nada malo de la clave.
        if matches!(response.status().as_u16(), 401 | 403) {
            check_status(provider, response).map_err(|failure| failure.message)?;
        }
        Ok(KeyInfo::default())
    }

    /// Vuelve a comprobar que es gratis justo antes de usar el modelo.
    fn verify_free(&self, provider: Provider, model: &str) -> Result<(), String> {
        if provider != Provider::OpenRouter {
            return if provider.allowed().iter().any(|(id, _)| *id == model) {
                Ok(())
            } else {
                Err(format!("Bloqueado: {model} no está en la lista gratuita."))
            };
        }
        if !has_free_id(model) {
            return Err(format!("Bloqueado: {model} no es un modelo gratuito."));
        }
        let info: Endpoints = self.get(provider, &format!("/models/{model}/endpoints"), None)?;
        if info.endpoints.is_empty() {
            return Err(format!("{model} no está disponible ahora mismo."));
        }
        if !info.endpoints.iter().all(|e| is_zero_pricing(&e.pricing)) {
            return Err(format!("Bloqueado: {model} ya no consta como gratuito."));
        }
        Ok(())
    }

    /// Envía la conversación y emite la respuesta a medida que llega.
    /// Termina siempre con `Done` o `Failed`, salvo que se cancele.
    pub fn chat(
        &self,
        key: &str,
        request: &ChatRequest,
        cancelled: &AtomicBool,
        mut emit: impl FnMut(StreamEvent),
    ) {
        let provider = request.provider;
        let mut run = || -> Result<(), Failure> {
            self.verify_free(provider, request.model)?;
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let response = self
                .agent
                .post(self.url(provider, "/chat/completions"))
                .config()
                .timeout_recv_response(Some(FIRST_RESPONSE_TIMEOUT))
                .build()
                .header("Authorization", format!("Bearer {key}"))
                .send_json(chat_body(request))
                .map_err(|error| Failure {
                    message: network_error(provider, &error),
                    try_another: true,
                })?;
            if let Some(limits) = read_limits(&response) {
                emit(StreamEvent::Limits(limits));
            }
            let response = check_status(provider, response)?;
            emit(StreamEvent::Accepted);
            let reader = BufReader::new(response.into_body().into_reader());
            read_stream(provider, reader, cancelled, &mut emit)
        };
        if let Err(failure) = run() {
            emit(StreamEvent::Failed(failure));
        }
    }
}

fn read_limits(response: &Response<Body>) -> Option<Limits> {
    let header = |name: &str| response.headers().get(name)?.to_str().ok();
    Some(Limits {
        limit: header("x-ratelimit-limit-requests")?.parse().ok()?,
        remaining: header("x-ratelimit-remaining-requests")?.parse().ok()?,
        reset: header("x-ratelimit-reset-requests")?.to_owned(),
    })
}

fn chat_body(request: &ChatRequest) -> Value {
    let ChatRequest {
        provider,
        model,
        messages,
        tools,
    } = *request;
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if tools != ToolUse::None {
        body["tools"] = crate::tools::definitions();
        let allowed = tools == ToolUse::Allowed;
        body["tool_choice"] = if allowed { "auto" } else { "none" }.into();
    }
    if provider == Provider::OpenRouter {
        // Precio máximo cero: si no hay proveedor gratuito, OpenRouter rechaza
        // la petición en lugar de usar uno de pago.
        body["provider"] = json!({
            "max_price": { "prompt": 0, "completion": 0, "request": 0, "image": 0 }
        });
    } else {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if provider == Provider::Groq && model.starts_with("qwen/") {
        // Separa el razonamiento de la respuesta.
        body["reasoning_format"] = "parsed".into();
    }
    body
}

fn read_stream(
    provider: Provider,
    mut reader: impl BufRead,
    cancelled: &AtomicBool,
    emit: &mut impl FnMut(StreamEvent),
) -> Result<(), Failure> {
    let mut line = Vec::new();
    let mut finish_reason = None;
    let mut calls: Vec<(String, FunctionDelta)> = Vec::new();
    loop {
        line.clear();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("Se cortó la conexión: {error}"))?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        // Las líneas que empiezan por ":" solo mantienen viva la conexión.
        let data = text.strip_prefix("data:").map(str::trim);
        if read == 0 || data == Some("[DONE]") {
            let Some(reason) = finish_reason else {
                return Err(String::from("La respuesta se cortó antes de terminar.").into());
            };
            let truncated = reason == "length";
            // Una petición cortada podría tener argumentos a medias.
            if !calls.is_empty() && !truncated {
                emit(StreamEvent::ToolCalls(finish_calls(calls)));
            }
            emit(StreamEvent::Done { truncated });
            return Ok(());
        }
        let Some(data) = data else { continue };
        let chunk: Chunk =
            serde_json::from_str(data).map_err(|error| unexpected(provider, &error))?;
        let usage = chunk.usage.or(chunk.x_groq.and_then(|extra| extra.usage));
        if let Some(usage) = usage {
            emit(StreamEvent::Usage(usage));
        }
        if let Some(error) = chunk.error {
            return Err(describe_error(provider, &error));
        }
        for choice in chunk.choices {
            if choice.finish_reason.is_some() {
                finish_reason = choice.finish_reason;
            }
            let Delta {
                content,
                reasoning,
                reasoning_content,
                tool_calls,
            } = choice.delta;
            for (position, delta) in tool_calls.into_iter().flatten().enumerate() {
                add_call(&mut calls, position, delta);
                emit(StreamEvent::Thinking);
            }
            match (content, reasoning.or(reasoning_content)) {
                (Some(text), _) if !text.is_empty() => emit(StreamEvent::Text(text)),
                (_, Some(text)) if !text.is_empty() => emit(StreamEvent::Thinking),
                _ => {}
            }
        }
    }
}

fn add_call(calls: &mut Vec<(String, FunctionDelta)>, position: usize, delta: ToolCallDelta) {
    // Ningún modelo pide tantas a la vez; evita reservar memoria sin límite.
    let index = delta.index.unwrap_or(position).min(63);
    if calls.len() <= index {
        calls.resize_with(index + 1, Default::default);
    }
    let (id, function) = &mut calls[index];
    if let Some(new) = delta.id.filter(|new| !new.is_empty()) {
        *id = new;
    }
    let part = delta.function.unwrap_or_default();
    if let Some(name) = part.name.filter(|name| !name.is_empty()) {
        function.name = Some(name);
    }
    if let Some(arguments) = part.arguments {
        function
            .arguments
            .get_or_insert_default()
            .push_str(&arguments);
    }
}

fn finish_calls(calls: Vec<(String, FunctionDelta)>) -> Vec<ToolCall> {
    let calls = calls.into_iter().enumerate();
    calls
        .filter_map(|(index, (id, function))| {
            let name = function.name?;
            let id = if id.is_empty() {
                format!("call_{index}")
            } else {
                id
            };
            Some(ToolCall::new(
                &id,
                &name,
                &function.arguments.unwrap_or_default(),
            ))
        })
        .collect()
}

fn network_error(provider: Provider, error: &ureq::Error) -> String {
    let name = provider.name();
    match error {
        ureq::Error::Timeout(_) => format!("{name} ha tardado demasiado en responder."),
        _ => format!("No se pudo conectar con {name}: {error}."),
    }
}

fn unexpected(provider: Provider, error: &serde_json::Error) -> String {
    format!("Respuesta inesperada de {}: {error}", provider.name())
}

fn check_status(provider: Provider, response: Response<Body>) -> Result<Response<Body>, Failure> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let mut body = String::new();
    // Aunque falle la lectura del detalle, el código HTTP ya explica el error.
    let _ = response
        .into_body()
        .into_reader()
        .take(64 * 1024)
        .read_to_string(&mut body);
    let mut error = ApiError::default();
    if let Ok(body) = serde_json::from_str::<ErrorBody>(&body) {
        error = body.error;
        if error.message.is_empty() {
            error.message = body.detail;
        }
    }
    error.code = status.as_u16().into();
    Err(describe_error(provider, &error))
}

fn describe_error(provider: Provider, error: &ApiError) -> Failure {
    let code = error.code.as_u64().unwrap_or(0);
    let name = provider.name();
    let summary = match code {
        401 => "La clave no es válida",
        402 => "Rechazado por falta de crédito; no se ha pagado nada",
        403 => "La cuenta no tiene permiso para esta petición",
        404 => "Este modelo no está disponible gratis ahora mismo",
        413 => "La conversación es demasiado larga para este límite gratuito",
        429 if error.is_from_provider() => "Este modelo está saturado ahora mismo",
        429 => "Límite gratuito alcanzado",
        _ => "El proveedor ha devuelto un error",
    };
    let message = format!("{name}: {summary} [{code}]. {}", error.message);
    Failure {
        message: message.trim_end().to_owned(),
        try_another: matches!(code, 404 | 413 | 429 | 500..=599),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        net::TcpListener,
        thread::{self, JoinHandle},
    };

    const FREE_ENDPOINT: &str =
        r#"{"data":{"endpoints":[{"pricing":{"prompt":"0","completion":"0","discount":0}}]}}"#;

    /// Servidor que contesta una respuesta por conexión y devuelve las peticiones.
    fn serve(responses: Vec<(u16, String)>) -> (Client, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client =
            Client::with_base_url(Some(format!("http://{}", listener.local_addr().unwrap())));
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut request).unwrap() > 0);
                }
                let lower = request.to_lowercase();
                if let Some(rest) = lower.split("content-length: ").nth(1) {
                    let length = rest.lines().next().unwrap().parse().unwrap();
                    let mut content = vec![0; length];
                    reader.read_exact(&mut content).unwrap();
                    request.push_str(&String::from_utf8(content).unwrap());
                } else if lower.contains("transfer-encoding: chunked") {
                    let mut line = String::new();
                    while line != "0\r\n" {
                        line.clear();
                        reader.read_line(&mut line).unwrap();
                        request.push_str(&line);
                    }
                    reader.read_line(&mut line).unwrap();
                }
                requests.push(request);
                let length = body.len();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
            requests
        });
        (client, handle)
    }

    fn chat(client: &Client, provider: Provider, model: &str) -> Vec<StreamEvent> {
        let mut events = Vec::new();
        let messages = [Message::new(Role::User, "hola".into())];
        let cancelled = AtomicBool::new(false);
        let request = ChatRequest {
            provider,
            model,
            messages: &messages,
            tools: ToolUse::None,
        };
        client.chat("clave", &request, &cancelled, |e| events.push(e));
        events
    }

    fn body(provider: Provider, tools: ToolUse) -> Value {
        chat_body(&ChatRequest {
            provider,
            model: "x",
            messages: &[],
            tools,
        })
    }

    fn stream(input: &str) -> (Result<(), Failure>, Vec<StreamEvent>) {
        let mut events = Vec::new();
        let result = read_stream(
            Provider::Groq,
            input.as_bytes(),
            &AtomicBool::new(false),
            &mut |e| events.push(e),
        );
        (result, events)
    }

    #[test]
    fn only_confirmed_zero_prices_are_free() {
        let model = |id: &str, pricing: Value| -> PricedModel {
            serde_json::from_value(json!({"id": id, "name": "x", "pricing": pricing})).unwrap()
        };
        let zero = json!({"prompt": "0", "completion": "0"});
        assert!(model("a/b:free", zero.clone()).is_free());
        assert!(!model("a/b", zero.clone()).is_free());
        assert!(!model("~a/latest:free", zero).is_free());
        for pricing in [
            json!({}),
            json!({"prompt": "0"}),
            json!({"prompt": "0", "completion": "0.0000001"}),
            json!({"prompt": "0", "completion": "0", "request": "0.01"}),
            json!({"prompt": "0", "completion": "-1"}),
            json!({"prompt": "0", "completion": null}),
            json!({"prompt": "0", "completion": "0", "overrides": []}),
        ] {
            assert!(!model("a/b:free", pricing.clone()).is_free(), "{pricing}");
        }
    }

    #[test]
    fn free_chat_streams_and_caps_the_price() {
        let sse = concat!(
            ": OPENROUTER PROCESSING\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"\",\"reasoning\":\"mmm\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"¡Hola!\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"total_tokens\":7,\"cost\":0}}\n\n",
            "data: [DONE]\n\n"
        );
        let (client, server) = serve(vec![(200, FREE_ENDPOINT.into()), (200, sse.into())]);
        let events = chat(&client, Provider::OpenRouter, "a/b:free");
        assert_eq!(events[0], StreamEvent::Accepted);
        assert_eq!(events[1], StreamEvent::Thinking);
        assert_eq!(events[2], StreamEvent::Text("¡Hola!".into()));
        assert!(matches!(&events[3], StreamEvent::Usage(u) if u.total_tokens == 7));
        assert_eq!(events[4], StreamEvent::Done { truncated: false });

        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /models/a/b:free/endpoints"));
        assert!(!requests[0].contains("clave"));
        assert!(requests[1].contains("Bearer clave"));
        assert_eq!(
            body(Provider::OpenRouter, ToolUse::Allowed)["provider"]["max_price"],
            json!({"prompt": 0, "completion": 0, "request": 0, "image": 0})
        );
        assert!(requests[1].contains("max_price"));
    }

    #[test]
    fn paid_models_never_reach_the_chat_endpoint() {
        let paid = r#"{"data":{"endpoints":[{"pricing":{"prompt":"0.1","completion":"0"}}]}}"#;
        // Solo hay una respuesta preparada: la comprobación del precio.
        let (client, server) = serve(vec![(200, paid.into())]);
        let blocked = |events: &[StreamEvent]| matches!(events, [StreamEvent::Failed(e)] if e.message.contains("Bloqueado"));
        assert!(blocked(&chat(&client, Provider::OpenRouter, "a/b:free")));
        assert_eq!(server.join().unwrap().len(), 1);

        for provider in Provider::ALL {
            assert!(blocked(&chat(&client, provider, "a/b")));
        }
    }

    #[test]
    fn http_errors_are_explained() {
        let error = r#"{"error":{"code":402,"message":"Key limit"}}"#;
        let (client, _server) = serve(vec![(200, FREE_ENDPOINT.into()), (402, error.into())]);
        let events = chat(&client, Provider::OpenRouter, "a/b:free");
        assert!(
            matches!(&events[..], [StreamEvent::Failed(e)] if e.message.contains("[402]") && e.message.contains("Key limit") && !e.try_another)
        );
    }

    #[test]
    fn busy_provider_is_not_confused_with_the_account_limit() {
        let describe = |error: Value| {
            describe_error(
                Provider::OpenRouter,
                &serde_json::from_value(error).unwrap(),
            )
            .message
        };
        for error in [
            json!({"code": 429, "message": "Provider returned error"}),
            json!({"code": 429, "message": "x", "metadata": {"provider_name": "Decart"}}),
        ] {
            assert!(describe(error).contains("saturado"));
        }
        let own_limit = json!({"code": 429, "message": "Rate limit exceeded: free-models-per-day"});
        assert!(describe(own_limit).contains("Límite gratuito"));
    }

    #[test]
    fn stream_errors_and_cuts_are_not_reported_as_success() {
        let (result, _) =
            stream("data: {\"error\":{\"code\":502,\"message\":\"caído\"},\"choices\":[]}\n");
        let failure = result.unwrap_err();
        assert!(failure.message.contains("caído") && failure.try_another);
        let (result, events) = stream("data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n");
        assert!(result.is_err());
        assert_eq!(events, [StreamEvent::Text("a".into())]);
    }

    #[test]
    fn charged_includes_the_upstream_provider() {
        let usage: Usage = serde_json::from_value(
            json!({"cost": 0, "cost_details": {"upstream_inference_cost": 0.2}}),
        )
        .unwrap();
        assert_eq!(usage.charged(), 0.2);
        let usage: Usage =
            serde_json::from_value(json!({"cost": 0, "cost_details": null})).unwrap();
        assert_eq!(usage.charged(), 0.0);
    }

    #[test]
    fn groq_usage_and_other_reasoning_fields_are_read() {
        let (result, events) = stream(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":null,\"reasoning_content\":\"mm\"}}],\"usage\":null}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":\"stop\"}]}\n",
            "data: {\"choices\":[],\"x_groq\":{\"id\":\"1\",\"usage\":{\"total_tokens\":9}}}\n",
            "data: [DONE]\n"
        ));
        assert!(result.is_ok());
        assert_eq!(events[0], StreamEvent::Thinking);
        assert!(matches!(&events[2], StreamEvent::Usage(u) if u.total_tokens == 9));
    }

    #[test]
    fn tool_calls_are_assembled_from_pieces() {
        let (result, events) = stream(concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"x\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a\\\"}\"}},{\"index\":1,\"function\":{\"name\":\"list_files\",\"arguments\":\"roto\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":null},\"finish_reason\":\"tool_calls\"}]}\n",
            "data: [DONE]\n"
        ));
        assert!(result.is_ok());
        let expected = vec![
            ToolCall::new("x", "read_file", r#"{"path":"a"}"#),
            ToolCall::new("call_1", "list_files", "{}"),
        ];
        assert!(events.contains(&StreamEvent::ToolCalls(expected)));
    }

    #[test]
    fn tools_are_sent_only_when_needed() {
        let body = |tools| body(Provider::Groq, tools);
        assert!(body(ToolUse::None).get("tools").is_none());
        assert_eq!(body(ToolUse::Forbidden)["tool_choice"], "none");
        assert_eq!(body(ToolUse::Allowed)["tool_choice"], "auto");
        let plain = serde_json::to_value(Message::new(Role::User, "a".into())).unwrap();
        assert_eq!(plain, json!({"role": "user", "content": "a"}));
    }

    #[test]
    fn only_reviewed_models_are_listed() {
        let listed =
            r#"{"data":[{"id":"openai/gpt-oss-20b","context_window":131072},{"id":"de/pago"}]}"#;
        let (client, _server) = serve(vec![(200, listed.into())]);
        let models = client.free_models(Provider::Groq, "clave").unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "GPT-OSS 20B");
        assert_eq!(models[0].context, Some(131_072));
    }

    #[test]
    fn nvidia_key_is_rejected_only_when_unauthorized() {
        let denied = r#"{"status":401,"title":"Unauthorized","detail":"Invalid JWT"}"#;
        let (client, _server) = serve(vec![(401, denied.into()), (429, String::new())]);
        let error = client.validate_new_key(Provider::Nvidia, "x").unwrap_err();
        assert!(error.contains("[401]") && error.contains("Invalid JWT"));
        assert!(client.validate_new_key(Provider::Nvidia, "x").is_ok());
    }

    #[test]
    #[ignore = "usa la red; no necesita clave"]
    fn live_services_answer_as_expected() {
        let client = Client::new();
        for provider in [Provider::OpenRouter, Provider::Nvidia] {
            let models = client.free_models(provider, "").unwrap();
            assert!(!models.is_empty());
            client.verify_free(provider, &models[0].id).unwrap();
        }
        for provider in [Provider::OpenRouter, Provider::Nvidia, Provider::Groq] {
            let error = client.validate_new_key(provider, "no-valida").unwrap_err();
            assert!(error.contains("[401]"), "{error}");
        }
    }
}
