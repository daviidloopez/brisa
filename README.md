# Brisa

App de terminal ligera, escrita en Rust, para usar varias IAs gratuitas desde un mismo sitio.

> En desarrollo. De momento permite chatear con los modelos gratuitos de OpenRouter.

## Objetivos

- **Ligera:** menos de 50 MB de RAM y CPU casi a cero en reposo. Solo redibuja cuando algo cambia.
- **Sin pagos por sorpresa:** solo modelos confirmados como gratuitos, sin saltos automáticos a modelos de pago.
- **Usos a la vista:** consumo diario y semanal de cada IA.

## Fases

- [x] 1. Proyecto base y ventana con pestañas
- [x] 2. OpenRouter: chat en directo, bloqueo de pagos y claves guardadas en Windows
- [ ] 3. NVIDIA, Groq y pestaña de usos
- [ ] 4. Modo puente para DeepSeek y Qwen
- [ ] 5. Agente de código, siempre con permiso
- [ ] 6. Medición de consumo y publicación del `.exe`

## Probarla

Necesitas [Rust](https://rustup.rs).

```sh
cargo run --release
```

1. Crea una clave en [openrouter.ai/keys](https://openrouter.ai/keys), sin añadir saldo ni tarjeta.
2. Pégala en la pestaña **Ajustes** (`F3`) y pulsa `Intro`. Se guarda en el Administrador de credenciales de Windows, nunca en archivos.
3. Vuelve al chat (`F1`) y escribe.

| Tecla | Acción |
| --- | --- |
| `Tab` / `Mayús+Tab` | Pestaña siguiente / anterior |
| `F1` `F2` `F3` | Chat, Usos, Ajustes |
| `Intro` | Enviar el mensaje |
| `Esc` | Detener la respuesta |
| `Ctrl+O` | Elegir modelo |
| `Ctrl+N` | Chat nuevo |
| `↑` `↓` `RePág` `AvPág` | Desplazar el chat |
| `Ctrl+C` | Salir |

## Protección contra pagos

- Solo aparecen modelos `:free` cuyos precios constan todos como cero. Los datos dudosos cuentan como de pago.
- El precio se vuelve a comprobar antes de cada mensaje, y cada petición lleva un precio máximo de cero.
- Si una respuesta indica algún coste, o sube el gasto de la clave, OpenRouter queda bloqueado hasta que lo desbloquees en Ajustes.
- La protección más fuerte es no tener saldo, tarjeta ni recarga automática en la cuenta.
