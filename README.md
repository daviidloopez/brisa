# Brisa

App de terminal ligera, escrita en Rust, para usar varias IAs gratuitas desde un mismo sitio.

> **Fase beta.** Ya se puede usar a diario, pero puede tener fallos y cambiar entre versiones. Permite chatear con modelos gratuitos de OpenRouter, NVIDIA y Groq, usar tu cuenta de ChatGPT con Codex, y trabajar en tus archivos con un agente.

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
- El antivirus puede retener cada versión nueva unas horas para analizarla.

## Créditos

Proyecto de [daviidloopez](https://github.com/daviidloopez), desarrollado con la ayuda de [Claude](https://claude.com/claude-code), la IA de Anthropic.
