//! Cliente de OpenRouter limitado a modelos gratuitos.

use std::{
    io::{BufRead, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use ureq::{
    Agent, Body,
    http::Response,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

const BASE_URL: &str = "https://openrouter.ai/api/v1";

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub context_length: Option<u64>,
    #[serde(default)]
    pricing: Map<String, Value>,
}

impl Model {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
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
    /// Coste cobrado por OpenRouter o por el proveedor final.
    pub fn charged(&self) -> f64 {
        let upstream = self
            .cost_details
            .as_ref()
            .and_then(|details| details.upstream_inference_cost);
        self.cost.unwrap_or(0.0).max(upstream.unwrap_or(0.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamEvent {
    Thinking,
    Text(String),
    Usage(Usage),
    Done { truncated: bool },
    Failed(String),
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
    error: Option<ApiError>,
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
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ApiError,
}

#[derive(Deserialize)]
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

pub struct Client {
    agent: Agent,
    base_url: String,
}

impl Client {
    pub fn new() -> Self {
        Self::with_base_url(BASE_URL)
    }

    fn with_base_url(base_url: &str) -> Self {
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
        Self {
            agent,
            base_url: base_url.to_owned(),
        }
    }

    fn get<T: DeserializeOwned>(&self, path: &str, key: Option<&str>) -> Result<T, String> {
        let mut request = self
            .agent
            .get(format!("{}{path}", self.base_url))
            .config()
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        if let Some(key) = key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let response = check_status(request.call().map_err(network_error)?)?;
        let reader = BufReader::new(response.into_body().into_reader());
        let envelope: Envelope<T> = serde_json::from_reader(reader)
            .map_err(|error| format!("Respuesta inesperada de OpenRouter: {error}"))?;
        Ok(envelope.data)
    }

    pub fn free_models(&self) -> Result<Vec<Model>, String> {
        let mut models: Vec<Model> = self.get("/models", None)?;
        models.retain(Model::is_free);
        models.shrink_to_fit();
        Ok(models)
    }

    pub fn key_info(&self, key: &str) -> Result<KeyInfo, String> {
        self.get("/key", Some(key))
    }

    /// Vuelve a comprobar el precio justo antes de usar el modelo.
    fn verify_free(&self, model: &str) -> Result<(), String> {
        if !has_free_id(model) {
            return Err(format!("Bloqueado: {model} no es un modelo gratuito."));
        }
        let info: Endpoints = self.get(&format!("/models/{model}/endpoints"), None)?;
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
        model: &str,
        messages: &[Message],
        cancelled: &AtomicBool,
        mut emit: impl FnMut(StreamEvent),
    ) {
        let result = self.verify_free(model).and_then(|()| {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let response = self
                .agent
                .post(format!("{}/chat/completions", self.base_url))
                .header("Authorization", format!("Bearer {key}"))
                .send_json(chat_body(model, messages))
                .map_err(network_error)?;
            let reader = check_status(response)?.into_body().into_reader();
            read_stream(BufReader::new(reader), cancelled, &mut emit)
        });
        if let Err(error) = result {
            emit(StreamEvent::Failed(error));
        }
    }
}

/// Precio máximo cero: si no hay proveedor gratuito, OpenRouter rechaza la
/// petición en lugar de usar uno de pago.
fn chat_body(model: &str, messages: &[Message]) -> Value {
    json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "provider": {
            "max_price": { "prompt": 0, "completion": 0, "request": 0, "image": 0 }
        }
    })
}

fn read_stream(
    mut reader: impl BufRead,
    cancelled: &AtomicBool,
    emit: &mut impl FnMut(StreamEvent),
) -> Result<(), String> {
    let mut line = Vec::new();
    let mut finish_reason = None;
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
                return Err("La respuesta se cortó antes de terminar.".into());
            };
            emit(StreamEvent::Done {
                truncated: reason == "length",
            });
            return Ok(());
        }
        let Some(data) = data else { continue };
        let chunk: Chunk = serde_json::from_str(data)
            .map_err(|error| format!("Respuesta inesperada de OpenRouter: {error}"))?;
        if let Some(usage) = chunk.usage {
            emit(StreamEvent::Usage(usage));
        }
        if let Some(error) = chunk.error {
            return Err(describe_error(&error));
        }
        for choice in chunk.choices {
            if choice.finish_reason.is_some() {
                finish_reason = choice.finish_reason;
            }
            match (choice.delta.content, choice.delta.reasoning) {
                (Some(text), _) if !text.is_empty() => emit(StreamEvent::Text(text)),
                (_, Some(text)) if !text.is_empty() => emit(StreamEvent::Thinking),
                _ => {}
            }
        }
    }
}

fn network_error(error: ureq::Error) -> String {
    format!("No se pudo conectar con OpenRouter: {error}")
}

fn check_status(response: Response<Body>) -> Result<Response<Body>, String> {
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
    let (message, metadata) = serde_json::from_str::<ErrorBody>(&body)
        .map(|body| (body.error.message, body.error.metadata))
        .unwrap_or_default();
    Err(describe_error(&ApiError {
        code: status.as_u16().into(),
        message,
        metadata,
    }))
}

fn describe_error(error: &ApiError) -> String {
    let code = error.code.as_u64().unwrap_or(0);
    let summary = match code {
        401 => "La clave de OpenRouter no es válida",
        402 => "OpenRouter lo ha rechazado por falta de crédito; no se ha pagado nada",
        403 => "OpenRouter no permite esta petición",
        404 => "No hay ningún proveedor gratuito disponible para este modelo",
        429 if error.is_from_provider() => {
            "Este modelo está saturado ahora mismo; elige otro con Ctrl+O o reintenta en un rato"
        }
        429 => "Límite gratuito alcanzado; espera un poco o elige otro modelo",
        _ => "OpenRouter ha devuelto un error",
    };
    format!("{summary} [{code}]. {}", error.message)
        .trim_end()
        .to_owned()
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
        let client = Client::with_base_url(&format!("http://{}", listener.local_addr().unwrap()));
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

    fn chat(client: &Client, model: &str) -> Vec<StreamEvent> {
        let mut events = Vec::new();
        let messages = [Message {
            role: Role::User,
            content: "hola".into(),
        }];
        let cancelled = AtomicBool::new(false);
        client.chat("clave", model, &messages, &cancelled, |e| events.push(e));
        events
    }

    fn stream(input: &str) -> (Result<(), String>, Vec<StreamEvent>) {
        let mut events = Vec::new();
        let result = read_stream(input.as_bytes(), &AtomicBool::new(false), &mut |e| {
            events.push(e)
        });
        (result, events)
    }

    #[test]
    fn only_confirmed_zero_prices_are_free() {
        let model = |id: &str, pricing: Value| -> Model {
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
        let events = chat(&client, "a/b:free");
        assert_eq!(events[0], StreamEvent::Thinking);
        assert_eq!(events[1], StreamEvent::Text("¡Hola!".into()));
        assert!(matches!(&events[2], StreamEvent::Usage(u) if u.total_tokens == 7));
        assert_eq!(events[3], StreamEvent::Done { truncated: false });

        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /models/a/b:free/endpoints"));
        assert!(!requests[0].contains("clave"));
        assert!(requests[1].contains("Bearer clave"));
        assert_eq!(
            chat_body("a/b:free", &[])["provider"]["max_price"],
            json!({"prompt": 0, "completion": 0, "request": 0, "image": 0})
        );
        assert!(requests[1].contains("max_price"));
    }

    #[test]
    fn paid_models_never_reach_the_chat_endpoint() {
        let paid = r#"{"data":{"endpoints":[{"pricing":{"prompt":"0.1","completion":"0"}}]}}"#;
        // Solo hay una respuesta preparada: la comprobación del precio.
        let (client, server) = serve(vec![(200, paid.into())]);
        let events = chat(&client, "a/b:free");
        assert!(matches!(&events[..], [StreamEvent::Failed(e)] if e.contains("Bloqueado")));
        assert_eq!(server.join().unwrap().len(), 1);

        let events = chat(&client, "a/b");
        assert!(matches!(&events[..], [StreamEvent::Failed(e)] if e.contains("Bloqueado")));
    }

    #[test]
    fn http_errors_are_explained() {
        let error = r#"{"error":{"code":402,"message":"Key limit"}}"#;
        let (client, _server) = serve(vec![(200, FREE_ENDPOINT.into()), (402, error.into())]);
        let events = chat(&client, "a/b:free");
        assert!(
            matches!(&events[..], [StreamEvent::Failed(e)] if e.contains("[402]") && e.contains("Key limit"))
        );
    }

    #[test]
    fn busy_provider_is_not_confused_with_the_account_limit() {
        let describe = |error: Value| describe_error(&serde_json::from_value(error).unwrap());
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
        assert!(result.unwrap_err().contains("caído"));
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
    #[ignore = "usa la red; no necesita clave"]
    fn live_catalogue_has_verified_free_models() {
        let client = Client::new();
        let models = client.free_models().unwrap();
        assert!(!models.is_empty());
        client.verify_free(&models[0].id).unwrap();
        assert!(client.key_info("no-valida").unwrap_err().contains("[401]"));
    }
}
