# Brisa

App de terminal ligera, escrita en Rust, para usar varias IAs gratuitas desde un mismo sitio.

> En desarrollo. De momento solo existe la ventana con pestañas; todavía no se conecta a ninguna IA.

## Objetivos

- **Ligera:** menos de 50 MB de RAM y CPU casi a cero en reposo. Solo redibuja cuando algo cambia.
- **Sin pagos por sorpresa:** solo modelos confirmados como gratuitos, sin saltos automáticos a modelos de pago.
- **Usos a la vista:** consumo diario y semanal de cada IA.

## Fases

- [x] 1. Proyecto base y ventana con pestañas
- [ ] 2. OpenRouter: chat en directo, bloqueo de pagos y claves guardadas en Windows
- [ ] 3. NVIDIA, Groq y pestaña de usos
- [ ] 4. Modo puente para DeepSeek y Qwen
- [ ] 5. Agente de código, siempre con permiso
- [ ] 6. Medición de consumo y publicación del `.exe`

## Probarla

Necesitas [Rust](https://rustup.rs).

```sh
cargo run --release
```

| Tecla | Acción |
| --- | --- |
| `Tab` / `→` | Pestaña siguiente |
| `Mayús+Tab` / `←` | Pestaña anterior |
| `1` `2` `3` | Ir a una pestaña |
| `q` / `Ctrl+C` | Salir |
