# Brisa

App de terminal ligera, escrita en Rust, para tener varias IAs gratuitas desde un mismo sitio.

> **Fase beta.** Ya se puede usar a diario, pero puede tener fallos y cambiar entre versiones. Permite chatear con modelos gratuitos de OpenRouter, NVIDIA y Groq, usar tu cuenta de ChatGPT con Codex, y trabajar en tus archivos con un agente.
>
> Claude Code no viene configurado porque lo utilizo como mi modelo principal y Brisa se mantiene como secundaria. Si quieres conectarlo, puedes hacerlo con el [prompt que se indica más abajo](#claude-code-con-tu-cuenta-de-claude).

![Pantalla de inicio de Brisa](docs/inicio.png)

## Objetivos

- **Ligera:** menos de 50 MB de RAM y CPU casi a cero en reposo. Solo redibuja cuando algo cambia.
- **Sin pagos por sorpresa:** solo modelos confirmados como gratuitos, sin saltos automáticos a modelos de pago.
- **Usos a la vista:** consumo diario y semanal de cada IA.

## Fases

- [x] 1. Proyecto base y ventana con pestañas
- [x] 2. OpenRouter: chat en directo, bloqueo de pagos y claves guardadas en Windows
- [x] 3. NVIDIA, Groq y pestaña de usos
- [x] 4. Agente de código, siempre con permiso
- [x] 5. Medición de consumo y publicación del `.exe`

## Instalarla

1. Descarga `brisa.exe` de la [última versión](https://github.com/daviidloopez/brisa/releases/latest) (Windows de 64 bits).
2. Guárdalo en una carpeta que esté en el `PATH`, para poder llamarlo desde cualquier sitio.
3. Abre una terminal en la carpeta de tu proyecto y escribe `brisa`. También puedes indicarla: `brisa C:\ruta\proyecto`.

El programa no está firmado, así que Windows o el antivirus pueden avisar la primera vez. Se compila en GitHub a partir de este código, y cada versión incluye su huella SHA-256.

Para compilarla tú, con [Rust](https://rustup.rs): `cargo run --release`.

## Primeros pasos

1. Crea una clave, sin añadir saldo ni tarjeta, en una o varias: [OpenRouter](https://openrouter.ai/keys), [NVIDIA](https://build.nvidia.com) o [Groq](https://console.groq.com/keys).
2. En la pestaña **Ajustes**, elige la IA con `↑` `↓`, pega la clave y pulsa `Intro`. Se guarda en el Administrador de credenciales de Windows, nunca en archivos.
3. Vuelve al chat y escribe.

Escribe `/` en el chat para ver los comandos. También funcionan en español.

| Comando | Acción |
| --- | --- |
| `/model` | Elegir la IA y el modelo |
| `/agent` | Activar o quitar el modo agente |
| `/new` | Charla nueva |
| `/retry` | Repetir la pregunta con otro modelo gratuito |
| `/chats` `/usage` `/settings` | Charlas, usos y ajustes |
| `/unlock` | Desbloquear OpenRouter tras revisar un coste |
| `/exit` | Guardar y salir |

`Tab` cambia de pestaña, `Esc` detiene la respuesta y `↑` `↓` desplazan el chat.

## Charlas guardadas

Cada conversación se guarda sola junto con la carpeta en la que trabajabas. En **Charlas**, `Intro` abre la elegida y vuelve a su carpeta, y `Supr` dos veces la borra.

Se guardan sin cifrar en `%APPDATA%\brisa\chats`, solo en tu equipo. Si el agente lee un archivo con posibles claves, como `.env`, ese contenido no se guarda; lo que escribas tú o responda la IA, sí.

## Modo agente

Con `/agent`, la IA puede trabajar en la carpeta donde abriste Brisa, o en la que indiques al abrirla.

- Con Codex los permisos son los mismos, pero usa sus propias herramientas y pide permiso también para buscar.
- **Sin preguntar:** listar, leer y buscar en los archivos del proyecto. Lo que lee se envía a la IA que hayas elegido.
- **Con tu permiso, una a una:** cambiar archivos, ejecutar comandos de PowerShell y leer archivos que suelen tener secretos, como `.env`.
- Los cambios de archivos no pueden salir del proyecto ni tocar `.git`. Un comando que permitas sí puede hacerlo: léelo antes.
- Los comandos no tienen límite de tiempo, para poder exportar vídeos con [FFmpeg](https://ffmpeg.org). Ves cuánto llevan y `Esc` los detiene.
- La IA tiene instrucciones de no sobrescribir vídeos, audios ni imágenes, y Brisa avisa si un comando de FFmpeg puede hacerlo. Aun así, guarda copia de los originales.
- Se detiene cada 20 pasos para no agotar el cupo gratuito.

## Codex con tu cuenta de ChatGPT

Funciona también con el plan gratuito, que tiene menos cupo. No necesita clave:

1. Instala [Codex](https://openai.com/codex) y ejecuta `codex login`.
2. En Brisa, escribe `/model` y elige uno de los modelos de **Codex**.

Brisa habla con el programa oficial y no lee tu sesión. Lo abre al preguntar y lo cierra al terminar; mientras tanto, Codex usa su propia memoria (unos 90 MB). Se bloquea si Codex está configurado con una clave de pago o si la cuenta tiene créditos que podrían gastarse.

## Claude Code con tu cuenta de Claude

No viene incluido, pero puedes añadirlo a tu copia. Necesitas [Rust](https://rustup.rs) y [Claude Code](https://claude.com/claude-code) con la sesión iniciada.

1. Clona este repositorio y abre Claude Code dentro de la carpeta.
2. Pega el prompt de abajo.
3. Compila tu versión con `cargo run --release`.

Gasta del límite de tu plan de Claude. Hazlo solo para ti y con tu propia cuenta: Anthropic [no permite](https://code.claude.com/docs/en/legal-and-compliance) que una app ofrezca a otras personas iniciar sesión con Claude ni que use sus planes en su nombre.

### Prompt para añadirlo

```text
Añade Claude Code como proveedor en esta copia personal de Brisa, usando mi propia
cuenta a través del programa oficial `claude` que ya tengo instalado.

Antes de programar:
- Lee README.md, src/codex.rs (es el modelo a seguir: abre un programa oficial, le
  pregunta y lo cierra), src/provider.rs, src/app.rs, src/main.rs y src/ui.rs.
- Comprueba las opciones reales con `claude --help` y la documentación actual de
  code.claude.com/docs (modo headless, referencia de la CLI y página legal). No te fíes
  de tu memoria. Si las normas ya no permiten este uso, para y dímelo.
- Enséñame un plan corto y espera mi visto bueno.

Cuenta y pagos:
- Ejecuta siempre el programa oficial `claude` con -p. No leas, copies ni guardes mis
  credenciales o tokens, no implementes un inicio de sesión y no llames a la API
  directamente.
- Antes de cada uso, comprueba con `claude auth status` que la sesión es la de mi plan
  de claude.ai. Si usa una clave de API u otro método de pago por uso, bloquéalo y
  explícalo. Quita ANTHROPIC_API_KEY y variables parecidas del entorno del proceso.

Chat:
- Crea src/claude.rs y añade el proveedor "Claude Code" a /model, Ajustes y Usos.
- Usa la salida stream-json para mostrar la respuesta según llega, pasa la conversación
  por la entrada estándar y no guardes sesiones en disco.
- En el chat normal, desactiva todas sus herramientas y los servidores MCP, y ejecútalo
  en una carpeta vacía, como hace Codex.
- Ábrelo solo para responder y ciérralo al terminar o al pulsar Esc, junto con los
  procesos que haya abierto. En reposo no debe quedar nada en marcha.
- Si se alcanza el límite del plan, muestra el error con claridad. En Usos cuenta
  peticiones y tokens, marcados como estimación.

Modo agente:
- Cada cambio de archivo y cada comando debe pasar por la pantalla de permisos de Brisa,
  con Rechazar marcado por defecto, y los archivos no pueden salir del proyecto ni tocar
  .git. Usa para ello solo un mecanismo documentado, como --permission-prompt-tool.
- Nunca uses bypassPermissions, --dangerously-skip-permissions ni permisos automáticos
  para escribir o ejecutar.
- Si no consigues que se respeten los permisos en una prueba real, deja Claude solo para
  chatear y dímelo.

Al terminar:
- Añade pruebas con respuestas simuladas, como las de src/codex.rs, y pasa
  `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` y `cargo test`.
- Haz una prueba real corta en una carpeta temporal: rechaza un cambio, acepta otro y
  comprueba que se respeta.
- No subas nada a GitHub ni publiques un .exe. Resume qué has cambiado, qué has probado
  de verdad y qué no.
```

## Protección contra pagos

- En OpenRouter solo aparecen modelos `:free` cuyos precios constan todos como cero. Los datos dudosos cuentan como de pago.
- El precio se vuelve a comprobar antes de cada mensaje, y cada petición lleva un precio máximo de cero.
- Si una respuesta indica algún coste, o sube el gasto de la clave, OpenRouter queda bloqueado hasta que lo desbloquees con `/unlock`.
- NVIDIA y Groq no publican precios en su catálogo: Brisa solo admite una lista cerrada de modelos y no puede ver si cobran. Son gratis mientras la cuenta no tenga método de pago.
- Brisa nunca cambia de modelo por su cuenta: solo lo propone.
- La protección más fuerte es no tener saldo, tarjeta ni recarga automática en la cuenta.

## Problemas conocidos

- **NVIDIA** a veces acepta la clave pero no llega a responder. Es un problema del que [informan más usuarios](https://forums.developer.nvidia.com/t/free-personal-account-v1-models-works-but-v1-chat-completions-hangs-indefinitely-request-to-enable-public-api-endpoints/393229) de su servicio. Tras 60 segundos, Brisa se rinde y propone otro modelo.
- Los modelos gratuitos de OpenRouter se saturan a ratos y su lista cambia sin aviso.
- El antivirus puede retener cada versión para analizarla.

## Créditos

Proyecto de [daviidloopez](https://github.com/daviidloopez), desarrollado con la ayuda de [Claude](https://claude.com/claude-code), la IA de Anthropic.

## Licencia

[MIT](LICENSE). Puedes usar, modificar y compartir Brisa si mantienes el aviso de la licencia. Se ofrece sin garantías.
