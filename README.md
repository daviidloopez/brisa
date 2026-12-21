# Brisa

App de terminal ligera, escrita en Rust, para usar varias IAs gratuitas desde un mismo sitio.

> En desarrollo. De momento permite chatear con modelos gratuitos de OpenRouter, NVIDIA y Groq.

## Objetivos

- **Ligera:** menos de 50 MB de RAM y CPU casi a cero en reposo. Solo redibuja cuando algo cambia.
- **Sin pagos por sorpresa:** solo modelos confirmados como gratuitos, sin saltos automáticos a modelos de pago.
- **Usos a la vista:** consumo diario y semanal de cada IA.

## Fases

- [x] 1. Proyecto base y ventana con pestañas
- [x] 2. OpenRouter: chat en directo, bloqueo de pagos y claves guardadas en Windows
- [x] 3. NVIDIA, Groq y pestaña de usos
- [ ] 4. Modo puente para DeepSeek y Qwen
- [ ] 5. Agente de código, siempre con permiso
- [ ] 6. Medición de consumo y publicación del `.exe`

## Probarla

Necesitas [Rust](https://rustup.rs).

```sh
cargo run --release
```

1. Crea una clave, sin añadir saldo ni tarjeta, en una o varias: [OpenRouter](https://openrouter.ai/keys), [NVIDIA](https://build.nvidia.com) o [Groq](https://console.groq.com/keys).
2. En la pestaña **Ajustes** (`F3`), elige la IA con `↑` `↓`, pega la clave y pulsa `Intro`. Se guarda en el Administrador de credenciales de Windows, nunca en archivos.
3. Vuelve al chat (`F1`) y escribe.

| Tecla | Acción |
| --- | --- |
| `Tab` / `Mayús+Tab` | Pestaña siguiente / anterior |
| `F1` `F2` `F3` | Chat, Usos, Ajustes |
| `Intro` | Enviar el mensaje |
| `Esc` | Detener la respuesta |
| `Ctrl+O` | Elegir modelo |
| `Ctrl+N` | Chat nuevo |
| `Ctrl+R` | Reintentar con el modelo gratuito que propone Brisa |
| `↑` `↓` `RePág` `AvPág` | Desplazar el chat |
| `Ctrl+C` | Salir |

## Protección contra pagos

- En OpenRouter solo aparecen modelos `:free` cuyos precios constan todos como cero. Los datos dudosos cuentan como de pago.
- El precio se vuelve a comprobar antes de cada mensaje, y cada petición lleva un precio máximo de cero.
- Si una respuesta indica algún coste, o sube el gasto de la clave, OpenRouter queda bloqueado hasta que lo desbloquees en Ajustes.
- NVIDIA y Groq no publican precios en su catálogo: Brisa solo admite una lista cerrada de modelos y no puede ver si cobran. Son gratis mientras la cuenta no tenga método de pago.
- Brisa nunca cambia de modelo por su cuenta: solo lo propone.
- La protección más fuerte es no tener saldo, tarjeta ni recarga automática en la cuenta.
