use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Text},
    widgets::{Block, Clear, List, ListState, Paragraph, Tabs, Wrap},
};

use crate::{
    app::{Activity, App, KeyStatus, Tab},
    openrouter::{KeyInfo, Role},
};

const ACCENT: Color = Color::Cyan;
const MAX_INPUT_LINES: usize = 6;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [header, body, notice, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(if app.notice.is_some() { 2 } else { 0 }),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    let titles = Tab::ALL.map(|tab| format!("F{} {}", tab.index() + 1, tab.title()));
    let tabs = Tabs::new(titles)
        .select(app.tab.index())
        .highlight_style(Style::new().fg(ACCENT).bold())
        .block(Block::bordered().title(" Brisa ".bold()));
    frame.render_widget(tabs, header);

    match app.tab {
        Tab::Chat => draw_chat(frame, app, body),
        Tab::Usage => draw_usage(frame, app, body),
        Tab::Settings => draw_settings(frame, app, body),
    }
    if let Some(text) = &app.notice {
        let text = Paragraph::new(text.as_str()).wrap(Wrap { trim: true });
        frame.render_widget(text.yellow(), notice);
    }
    let help = match app.tab {
        _ if app.picker.is_some() => "↑↓: elegir · Intro: usar · Esc: cerrar",
        Tab::Chat if app.is_busy() => "Esc: detener · ↑↓: desplazar · Ctrl+C: salir",
        Tab::Chat => {
            "Intro: enviar · Ctrl+O: modelo · Ctrl+N: nuevo chat · ↑↓: desplazar · Ctrl+C: salir"
        }
        Tab::Usage => "r: actualizar · Tab: cambiar pestaña · Ctrl+C: salir",
        Tab::Settings => "Intro: guardar clave · Ctrl+D: borrar clave · Ctrl+C: salir",
    };
    frame.render_widget(Paragraph::new(help).dark_gray(), footer);

    if app.picker.is_some() {
        draw_picker(frame, app);
    }
}

fn draw_chat(frame: &mut Frame, app: &mut App, area: Rect) {
    let width = usize::from(area.width.saturating_sub(2));
    let (lines, row, column) = app.input.wrapped(width);
    let visible = lines.len().min(MAX_INPUT_LINES);
    let [history, input] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(visible as u16 + 2)]).areas(area);

    let model = app.state.model.as_deref().unwrap_or("sin modelo");
    let block = Block::bordered().title(format!(" {model} "));
    let inner = block.inner(history);
    let content = Paragraph::new(conversation(app)).wrap(Wrap { trim: false });
    let overflow = content
        .line_count(inner.width)
        .saturating_sub(usize::from(inner.height));
    let scroll = app.scroll.min(overflow);
    let offset = u16::try_from(overflow - scroll).unwrap_or(u16::MAX);
    frame.render_widget(content.scroll((offset, 0)).block(block), history);
    app.scroll = scroll;

    // Con textos largos se muestra la parte donde está el cursor.
    let first = (row + 1).saturating_sub(visible);
    let text: Vec<Line> = lines.into_iter().skip(first).map(Line::from).collect();
    let block = Block::bordered()
        .title(" Mensaje ")
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(input);
    frame.render_widget(Paragraph::new(text).block(block), input);
    set_cursor(frame, app, inner, row - first, column);
}

fn set_cursor(frame: &mut Frame, app: &App, inner: Rect, row: usize, column: usize) {
    if app.picker.is_none() && row < usize::from(inner.height) && column < usize::from(inner.width)
    {
        frame.set_cursor_position((inner.x + column as u16, inner.y + row as u16));
    }
}

fn conversation(app: &App) -> Text<'_> {
    let mut text = Text::default();
    if app.entries.is_empty() {
        text.push_line(match app.key {
            KeyStatus::Missing => "Para empezar, añade tu clave de OpenRouter en Ajustes (F3).",
            _ => "Escribe tu pregunta abajo y pulsa Intro.",
        });
        return text;
    }
    for entry in &app.entries {
        text.push_line(match entry.message.role {
            Role::User => "Tú".green().bold(),
            Role::Assistant => "IA".fg(ACCENT).bold(),
        });
        for line in entry.message.content.lines() {
            text.push_line(line.replace('\t', "    "));
        }
        if let Some(note) = &entry.note {
            text.push_line(note.as_str().yellow());
        }
        text.push_line("");
    }
    let status = match app.activity {
        Activity::Idle => return text,
        Activity::Waiting => "Esperando respuesta…",
        Activity::Thinking => "Pensando…",
        Activity::Writing => "Escribiendo…",
    };
    text.push_line(status.dark_gray());
    text
}

fn draw_usage(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines = vec![Line::from("OpenRouter".bold())];
    match &app.key {
        KeyStatus::Valid(info) => lines.extend(key_usage(info)),
        status => lines.push(key_summary(status).into()),
    }
    lines.push(format!("Tokens desde que abriste Brisa: {}", app.session_tokens).into());
    lines.push("".into());
    lines.push("NVIDIA, Groq y el historial semanal llegarán en la fase 3.".into());
    let content = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(content.block(Block::bordered().title(" Usos ")), area);
}

fn key_usage(info: &KeyInfo) -> Vec<Line<'static>> {
    let requests = match &info.free_model_daily_requests {
        Some(day) => format!(
            "Peticiones gratis hoy: {} de {} (quedan {}). Se reinicia a las 00:00 UTC.",
            day.used,
            day.limit,
            day.remaining.max(0)
        ),
        None => "OpenRouter no ha indicado las peticiones de hoy.".into(),
    };
    vec![
        requests.into(),
        format!("Gasto total de la clave: ${}", info.usage).into(),
    ]
}

fn key_summary(status: &KeyStatus) -> String {
    match status {
        KeyStatus::Checking => "Comprobando la clave…".into(),
        KeyStatus::Missing => "Sin clave guardada.".into(),
        KeyStatus::Problem(error) => format!("No se ha podido comprobar la clave. {error}"),
        KeyStatus::Valid(info) => match info.limit {
            Some(limit) => format!("Clave guardada y válida. Límite de gasto: ${limit}."),
            None => "Clave guardada y válida, sin límite de gasto propio.".into(),
        },
    }
}

fn draw_settings(frame: &mut Frame, app: &App, area: Rect) {
    let [input, info] = Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(area);

    let block = Block::bordered()
        .title(" Clave de OpenRouter: pégala y pulsa Intro ")
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(input);
    let typed = app.key_input.text().chars().count();
    let shown = typed.min(usize::from(inner.width.saturating_sub(1)));
    frame.render_widget(Paragraph::new("•".repeat(shown)).block(block), input);
    set_cursor(frame, app, inner, 0, shown);

    let mut lines = vec![
        Line::from(key_summary(&app.key)),
        "Se guarda en el Administrador de credenciales de Windows.".into(),
        "".into(),
    ];
    match &app.state.lock {
        Some(reason) => {
            lines.push(Line::from(format!("BLOQUEADO: {reason}.").red().bold()));
            lines.push("Revisa tu cuenta en openrouter.ai/activity.".into());
            lines.push("Si todo está bien, pulsa Ctrl+U para desbloquear.".into());
        }
        None => lines.push("Protección contra pagos: activa.".green().into()),
    }
    match &app.models_error {
        Some(error) => lines.push(format!("Modelos no cargados: {error}").into()),
        None => lines.push(format!("Modelos gratuitos disponibles: {}", app.models.len()).into()),
    }
    let content = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(content.block(Block::bordered().title(" Estado ")), info);
}

fn draw_picker(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let height = (app.models.len() as u16 + 2).min(area.height.saturating_sub(2));
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [area] = Layout::horizontal([Constraint::Percentage(80)])
        .flex(Flex::Center)
        .areas(area);
    let items = app.models.iter().map(|model| {
        let context = model.context_length.unwrap_or(0) / 1000;
        format!("{}  ·  contexto {context}k", model.name)
    });
    let list = List::new(items)
        .highlight_symbol("> ")
        .highlight_style(Style::new().fg(ACCENT).bold())
        .block(Block::bordered().title(" Modelos gratuitos "));
    let mut state = ListState::default().with_selected(app.picker);
    frame.render_widget(Clear, area);
    frame.render_stateful_widget(list, area, &mut state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Entry, Msg},
        openrouter::Message,
        store::State,
    };
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        terminal.backend().to_string()
    }

    fn app() -> App {
        let mut app = App::new(State::default());
        let models = json!([{"id": "a/b:free", "name": "Modelo B", "context_length": 128000}]);
        app.handle(Msg::Models(Ok(serde_json::from_value(models).unwrap())));
        app
    }

    fn reply(app: &mut App, content: String) {
        app.entries.push(Entry {
            message: Message {
                role: Role::Assistant,
                content,
            },
            note: None,
        });
    }

    #[test]
    fn shows_every_tab() {
        let mut app = app();
        for (tab, text) in [
            (Tab::Chat, "Escribe tu pregunta"),
            (Tab::Usage, "Tokens desde"),
            (Tab::Settings, "Protección contra pagos: activa"),
        ] {
            app.tab = tab;
            assert!(render(&mut app, 100, 20).contains(text));
        }
    }

    #[test]
    fn follows_the_end_and_clamps_the_scroll() {
        let mut app = app();
        let lines: Vec<_> = (0..100).map(|n| format!("línea {n}.")).collect();
        reply(&mut app, lines.join("\n"));
        assert!(render(&mut app, 60, 20).contains("línea 99."));
        app.scroll = 10_000;
        assert!(render(&mut app, 60, 20).contains("línea 0."));
        assert!(app.scroll < 200);
    }

    #[test]
    fn never_shows_the_key() {
        let mut app = app();
        app.tab = Tab::Settings;
        app.key_input.set("sk-secreta".into());
        let screen = render(&mut app, 100, 20);
        assert!(!screen.contains("secreta") && screen.contains("••••"));
    }

    #[test]
    fn shows_daily_requests_and_lock() {
        let mut app = app();
        let info = json!({"usage": 0, "free_model_daily_requests": {"used": 3, "limit": 50, "remaining": 47}});
        app.key = KeyStatus::Valid(serde_json::from_value(info).unwrap());
        app.tab = Tab::Usage;
        assert!(render(&mut app, 100, 20).contains("3 de 50 (quedan 47)"));
        app.state.lock = Some("coste".into());
        app.tab = Tab::Settings;
        assert!(render(&mut app, 100, 20).contains("BLOQUEADO: coste"));
    }

    #[test]
    fn survives_tiny_windows() {
        let mut app = app();
        reply(&mut app, "hola ".repeat(50));
        app.input.set("texto largo ".repeat(20));
        app.notice = Some("aviso".into());
        for picker in [None, Some(0)] {
            app.picker = picker;
            for tab in Tab::ALL {
                app.tab = tab;
                for (width, height) in [(1, 1), (2, 3), (5, 2), (20, 6)] {
                    render(&mut app, width, height);
                }
            }
        }
    }
}
