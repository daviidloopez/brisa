use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Clear, List, ListState, Paragraph, Wrap},
};

use similar::{ChangeTag, TextDiff};

use crate::{
    app::{Activity, App, KeyStatus, Permission, Tab},
    codex::{Approval, FileDiff},
    commands::Info,
    editor::Editor,
    files::Change,
    logo,
    provider::{KeyInfo, Provider, Role},
    tools::{self, Action},
    usage,
};

const ACCENT: Color = Color::Cyan;
const MAX_INPUT_LINES: usize = 6;

fn panel() -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::DarkGray))
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [header, body, notice, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(if app.notice.is_some() { 2 } else { 0 }),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    frame.render_widget(tab_bar(app.tab, usize::from(header.width)), header);

    match app.tab {
        Tab::Chat => draw_chat(frame, app, body),
        Tab::Usage => draw_usage(frame, app, body),
        Tab::Settings => draw_settings(frame, app, body),
        Tab::Chats => draw_chats(frame, app, body),
    }
    if let Some(text) = &app.notice {
        let text = Paragraph::new(text.as_str()).wrap(Wrap { trim: true });
        frame.render_widget(text.yellow(), notice);
    }
    let help = match app.tab {
        _ if app.picker.is_some() => "↑↓: elegir · Intro: usar · Esc: cerrar",
        Tab::Chat if app.permission.is_some() => {
            "← →: elegir · Intro: confirmar · ↑↓: ver todo · Esc: detener"
        }
        Tab::Chat if app.is_busy() => "Esc: detener · ↑↓: desplazar",
        Tab::Chat => "/: comandos · Intro: enviar · /exit: salir",
        Tab::Usage => "r: actualizar",
        Tab::Settings => "↑↓: elegir IA · Intro: guardar clave · Supr: borrar clave",
        Tab::Chats => "↑↓: elegir · Intro: abrir · Supr: borrar",
    };
    frame.render_widget(Paragraph::new(help).dark_gray(), footer);

    if app.picker.is_some() {
        draw_picker(frame, app);
    }
}

fn draw_chat(frame: &mut Frame, app: &mut App, area: Rect) {
    if app.permission.is_some() {
        draw_permission(frame, app, area);
        return;
    }
    let history = draw_input(frame, app, &app.input, area);
    let model = app.model_name().unwrap_or("sin modelo");
    let mode = if app.agent { "AGENTE · " } else { "" };
    let title = format!(" {mode}{} · {model} ", app.state.provider.name());
    let folder = format!(" Carpeta: {} ", visible(&app.project));
    let block = panel().title(title).title_bottom(folder.dark_gray());
    if app.entries.is_empty() {
        draw_welcome(frame, app, block, history);
    } else {
        draw_history(frame, app, block, history);
    }
    let menu = app.menu();
    if !menu.is_empty() {
        draw_menu(frame, app, &menu, history);
    }
}

fn draw_permission(frame: &mut Frame, app: &mut App, area: Rect) {
    let Some(permission) = &app.permission else {
        return;
    };
    let [area, buttons] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    let button = |label: &'static str, color: Color, is_selected: bool| {
        if is_selected {
            label.bold().fg(Color::Black).bg(color)
        } else {
            label.dark_gray()
        }
    };
    let choices = Line::from(vec![
        " ".into(),
        button("  Rechazar  ", Color::Red, !app.permission_allow),
        "  ".into(),
        button("  Permitir  ", Color::Green, app.permission_allow),
    ]);
    frame.render_widget(choices, buttons);
    let (title, text) = match permission {
        Permission::Codex(Approval::Patch(changes)) => {
            ("¿Permitir estos cambios de Codex?", codex_diff(changes))
        }
        Permission::Codex(Approval::Run { command, reason }) => {
            let reason = reason
                .as_deref()
                .map(|reason| format!("Motivo de Codex: {reason}"));
            (
                "¿Permitir este comando de Codex?",
                command_text(command, reason),
            )
        }
        Permission::Tool(Action::Write(change)) => {
            ("¿Permitir este cambio?", diff(std::slice::from_ref(change)))
        }
        Permission::Tool(Action::Run(command)) => {
            ("¿Permitir este comando?", command_text(command, None))
        }
        Permission::Tool(Action::ReadSecret { name, .. }) => (
            "¿Permitir leer este archivo?",
            Text::from(vec![
                Line::from(visible(name).bold()),
                "".into(),
                "Puede contener contraseñas o claves, y su contenido se enviaría a la IA."
                    .yellow()
                    .into(),
            ]),
        ),
    };
    app.permission_scroll = draw_scrolled(frame, title, text, app.permission_scroll, area);
}

fn command_text(command: &str, reason: Option<String>) -> Text<'static> {
    let mut text = Text::from(vec![
        Line::from("Se ejecutará en PowerShell con tus permisos:"),
        "".into(),
    ]);
    text.extend(plain(command).bold());
    text.push_line("");
    if let Some(reason) = reason {
        text.extend(plain(&reason));
    }
    if tools::may_overwrite_media(command) {
        text.push_line(
            "ATENCIÓN: lleva -y, así que puede sobrescribir un archivo."
                .red()
                .bold(),
        );
    }
    text.push_line(
        "Puede afectar a cosas fuera del proyecto. Si no lo entiendes, recházalo.".yellow(),
    );
    text
}

fn codex_diff(changes: &[FileDiff]) -> Text<'static> {
    let mut text = Text::default();
    for change in changes {
        text.push_line(visible(&change.describe()).fg(ACCENT).bold());
        for line in change.diff.lines() {
            let shown = visible(line);
            text.push_line(match line.chars().next() {
                Some('-') => shown.red(),
                Some('+') => shown.green(),
                _ => shown.into(),
            });
        }
        text.push_line("");
    }
    text
}

/// Dibuja un texto desde arriba, avisa si queda más y devuelve la posición
/// corregida.
fn draw_scrolled(frame: &mut Frame, title: &str, text: Text, scroll: usize, area: Rect) -> usize {
    let block = panel().border_style(Style::new().fg(ACCENT));
    let inner = block.inner(area);
    let content = Paragraph::new(text).wrap(Wrap { trim: false });
    let overflow = content
        .line_count(inner.width)
        .saturating_sub(usize::from(inner.height));
    let scroll = scroll.min(overflow);
    let more = if scroll < overflow {
        "— hay más abajo ↓ "
    } else {
        ""
    };
    let block = block.title(format!(" {title} {more}"));
    let offset = u16::try_from(scroll).unwrap_or(u16::MAX);
    frame.render_widget(content.scroll((offset, 0)).block(block), area);
    scroll
}

/// Hace visibles los caracteres que podrían ocultar parte de un texto.
fn visible(line: &str) -> String {
    line.replace('\t', "    ")
        .chars()
        .map(|c| match c {
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

/// Dibuja la caja de texto abajo y devuelve el espacio que queda libre.
fn draw_input(frame: &mut Frame, app: &App, editor: &Editor, area: Rect) -> Rect {
    let width = usize::from(area.width.saturating_sub(2));
    let (lines, row, column) = editor.wrapped(width);
    let visible = lines.len().min(MAX_INPUT_LINES);
    let [rest, input] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(visible as u16 + 2)]).areas(area);

    // Con textos largos se muestra la parte donde está el cursor.
    let first = (row + 1).saturating_sub(visible);
    let text: Vec<Line> = lines.into_iter().skip(first).map(Line::from).collect();
    let block = panel()
        .title(" Mensaje ")
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(input);
    frame.render_widget(Paragraph::new(text).block(block), input);
    set_cursor(frame, app, inner, row - first, column);
    rest
}

fn plain(text: &str) -> Text<'static> {
    text.lines().map(|line| Line::from(visible(line))).collect()
}

fn diff(changes: &[Change]) -> Text<'static> {
    let mut text = Text::default();
    for change in changes {
        let kind = if change.old.is_some() {
            "Modifica"
        } else {
            "Crea"
        };
        text.push_line(
            format!("{kind} {}", visible(&change.name))
                .fg(ACCENT)
                .bold(),
        );
        let old = change.old.as_deref().unwrap_or_default();
        let diff = TextDiff::from_lines(old, change.new.as_str());
        for group in diff.grouped_ops(3) {
            text.push_line("···".dark_gray());
            for line in group.iter().flat_map(|op| diff.iter_changes(op)) {
                let value = visible(line.value().trim_end_matches(['\r', '\n']));
                text.push_line(match line.tag() {
                    ChangeTag::Delete => format!("- {value}").red(),
                    ChangeTag::Insert => format!("+ {value}").green(),
                    ChangeTag::Equal => format!("  {value}").into(),
                });
            }
        }
        text.push_line("");
    }
    text
}

fn set_cursor(frame: &mut Frame, app: &App, inner: Rect, row: usize, column: usize) {
    if app.picker.is_none() && row < usize::from(inner.height) && column < usize::from(inner.width)
    {
        frame.set_cursor_position((inner.x + column as u16, inner.y + row as u16));
    }
}

/// Pestañas como las de un navegador: la activa queda unida al contenido.
fn tab_bar(active: Tab, width: usize) -> Text<'static> {
    const BRAND: &str = " ≋ Brisa  ";
    const HINT: &str = "Tab para cambiar ";
    let line = Style::new().fg(Color::DarkGray);
    let brand_width = BRAND.chars().count();
    let mut top = vec![Span::raw(" ".repeat(brand_width))];
    let mut middle = vec![BRAND.fg(ACCENT).bold()];
    let mut bottom = vec![Span::styled("─".repeat(brand_width), line)];
    let mut used = brand_width;
    for tab in Tab::ALL {
        let title = tab.title();
        let inner = title.chars().count() + 2;
        used += inner + 2;
        if tab == active {
            top.push(Span::styled(format!("╭{}╮", "─".repeat(inner)), line));
            middle.push(Span::styled("│", line));
            middle.push(format!(" {title} ").fg(ACCENT).bold());
            middle.push(Span::styled("│", line));
            bottom.push(Span::styled(format!("╯{}╰", " ".repeat(inner)), line));
        } else {
            top.push(" ".repeat(inner + 2).into());
            middle.push(format!("  {title}  ").dark_gray());
            bottom.push(Span::styled("─".repeat(inner + 2), line));
        }
    }
    let free = width.saturating_sub(used);
    let hint_width = HINT.chars().count();
    if free > hint_width {
        middle.push(" ".repeat(free - hint_width).into());
        middle.push(HINT.dark_gray());
    }
    bottom.push(Span::styled("─".repeat(free), line));
    Text::from(vec![
        Line::from(top),
        Line::from(middle),
        Line::from(bottom),
    ])
}

fn draw_history(frame: &mut Frame, app: &mut App, block: Block, history: Rect) {
    let inner = block.inner(history);
    let content = Paragraph::new(conversation(app)).wrap(Wrap { trim: false });
    let overflow = content
        .line_count(inner.width)
        .saturating_sub(usize::from(inner.height));
    let scroll = app.scroll.min(overflow);
    let offset = u16::try_from(overflow - scroll).unwrap_or(u16::MAX);
    frame.render_widget(content.scroll((offset, 0)).block(block), history);
    app.scroll = scroll;
}

/// Pantalla de inicio, centrada en el espacio del chat.
fn draw_welcome(frame: &mut Frame, app: &App, block: Block, area: Rect) {
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let has_keys = app
        .keys
        .iter()
        .any(|key| !matches!(key, KeyStatus::Missing));
    let mut lines = logo::lines(usize::from(inner.width));
    lines.push("".into());
    lines.push("Varias IAs gratis, en una sola terminal".into());
    lines.push(format!("v{}", env!("CARGO_PKG_VERSION")).dark_gray().into());
    lines.push("".into());
    lines.push(if has_keys {
        "Escribe tu pregunta, o / para ver los comandos".into()
    } else {
        "Para empezar, escribe /settings y añade la clave de una IA"
            .yellow()
            .into()
    });
    if app.agent {
        lines.push(
            "Agente activado: puede trabajar en esta carpeta"
                .fg(ACCENT)
                .into(),
        );
    }
    let height = (lines.len() as u16).min(inner.height);
    let [center] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(inner);
    frame.render_widget(Paragraph::new(lines).centered(), center);
}

/// Menú de comandos, justo encima de la caja de texto.
fn draw_menu(frame: &mut Frame, app: &App, menu: &[&Info], area: Rect) {
    let height = (menu.len() as u16 + 2).min(area.height);
    let [_, area] = Layout::vertical([Constraint::Min(0), Constraint::Length(height)]).areas(area);
    let items = menu.iter().map(|info| {
        Line::from(vec![
            format!("{:<11}", info.name).fg(ACCENT).bold(),
            info.description.into(),
        ])
    });
    let list = List::new(items)
        .highlight_symbol("› ")
        .highlight_style(Style::new().bg(Color::DarkGray))
        .block(panel().title(" Comandos "));
    let mut state = ListState::default().with_selected(Some(app.menu_index));
    frame.render_widget(Clear, area);
    frame.render_stateful_widget(list, area, &mut state);
}

fn clock(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds / 60 % 60),
    }
}

fn conversation(app: &App) -> Text<'_> {
    let mut text = Text::default();
    for entry in &app.entries {
        match entry.message.role {
            Role::User => text.push_line("Tú".green().bold()),
            Role::Assistant => text.push_line("IA".fg(ACCENT).bold()),
            Role::System => continue,
            Role::Tool => {
                // El resultado completo es para la IA; aquí basta un resumen.
                let first = entry.message.content.lines().next().unwrap_or_default();
                text.push_line(format!("  ↳ {}", visible(first)).dark_gray());
                continue;
            }
        }
        for line in entry.message.content.lines() {
            text.push_line(line.replace('\t', "    "));
        }
        for call in &entry.message.tool_calls {
            text.push_line(format!("→ {}", visible(&tools::describe(call))).fg(ACCENT));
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
        Activity::UsingTools => "Trabajando…",
    };
    let seconds = app.sent_at.map_or(0, |sent| sent.elapsed().as_secs());
    text.push_line(format!("{status} {}", clock(seconds)).dark_gray());
    if app.activity == Activity::UsingTools && seconds >= 60 {
        text.push_line("Puede tardar bastante si es un vídeo. Esc: detener.".dark_gray());
    }
    text
}

fn draw_usage(frame: &mut Frame, app: &App, area: Rect) {
    let today = usage::today();
    let mut lines: Vec<Line> = vec![];
    for provider in Provider::ALL {
        lines.push(provider.name().fg(ACCENT).bold().into());
        match (app.key(provider), provider) {
            (KeyStatus::Valid(info), Provider::OpenRouter) => lines.extend(key_usage(info)),
            (KeyStatus::Valid(_), Provider::Groq) => lines.push(groq_usage(app).into()),
            (KeyStatus::Valid(_), Provider::Nvidia) => {
                lines.push("NVIDIA no informa del uso; su límite es por minuto.".into());
            }
            (KeyStatus::Valid(info), Provider::Codex) => lines.extend(codex_usage(info)),
            (status, provider) => lines.push(key_summary(provider, status).into()),
        }
        let [day, week] = [1, 7].map(|days| {
            let count = app.history.total(provider.key_name(), today, days);
            format!("{} peticiones y {} tokens", count.requests, count.tokens)
        });
        let counted = format!("Contado por Brisa: hoy {day}; en 7 días, {week}");
        lines.push(counted.dark_gray().into());
        lines.push("".into());
    }
    lines.push("Lo contado por Brisa es una estimación. Los días cambian a las 00:00 UTC.".into());
    let content = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(content.block(panel().title(" Usos ")), area);
}

fn codex_usage(info: &KeyInfo) -> Vec<Line<'static>> {
    let Some(limits) = &info.codex else {
        return vec!["Pulsa r para consultar el cupo de tu cuenta.".into()];
    };
    let mut lines = vec![Line::from(format!("Plan de ChatGPT: {}", limits.plan))];
    lines.extend(limits.windows.iter().map(|w| Line::from(w.describe())));
    lines
}

fn groq_usage(app: &App) -> String {
    match &app.groq_limits {
        Some(limits) => format!(
            "Peticiones diarias: quedan {} de {}. Se recuperan en {}.",
            limits.remaining, limits.limit, limits.reset
        ),
        None => "Verás el límite de Groq tras su primera respuesta.".into(),
    }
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

fn key_summary(provider: Provider, status: &KeyStatus) -> String {
    if provider == Provider::Codex {
        return match status {
            KeyStatus::Checking => "Buscando Codex…".into(),
            KeyStatus::Missing => "No está instalado.".into(),
            KeyStatus::Problem(error) => error.clone(),
            KeyStatus::Valid(info) => match &info.codex {
                Some(limits) => format!("Conectado con tu cuenta de ChatGPT ({}).", limits.plan),
                None => "Instalado. Usa su propia sesión, sin clave.".into(),
            },
        };
    }
    match status {
        KeyStatus::Checking => "Comprobando la clave…".into(),
        KeyStatus::Missing => "Sin clave guardada.".into(),
        KeyStatus::Problem(error) => format!("No se ha podido comprobar la clave. {error}"),
        KeyStatus::Valid(info) => match info.limit {
            Some(limit) => format!("Clave guardada y válida. Límite de gasto: ${limit}."),
            None => "Clave guardada.".into(),
        },
    }
}

fn draw_chats(frame: &mut Frame, app: &App, area: Rect) {
    let block = panel().title(" Charlas guardadas ");
    if app.chats.is_empty() {
        let text = "Aún no hay charlas. Se guardan solas al recibir la primera respuesta.";
        let content = Paragraph::new(text).wrap(Wrap { trim: true });
        frame.render_widget(content.block(block), area);
        return;
    }
    let items = app.chats.iter().map(|chat| {
        let is_open = app.chat_id.as_ref() == Some(&chat.id);
        let mark = if is_open { " (abierta)" } else { "" };
        let details = format!("{} · {} mensajes", chat.age(), chat.messages);
        Text::from(vec![
            Line::from(format!("{}{mark}", visible(&chat.title)).bold()),
            Line::from(format!("Carpeta: {}", visible(&chat.folder)).fg(ACCENT)),
            Line::from(details.dark_gray()),
        ])
    });
    let list = List::new(items).highlight_symbol("> ").block(block);
    let mut state = ListState::default().with_selected(Some(app.selected_chat));
    frame.render_stateful_widget(list, area, &mut state);
}

fn draw_settings(frame: &mut Frame, app: &App, area: Rect) {
    let [providers, input, info] = Layout::vertical([
        Constraint::Length(Provider::ALL.len() as u16 + 2),
        Constraint::Length(3),
        Constraint::Min(0),
    ])
    .areas(area);

    let provider = app.settings_provider;
    let items = Provider::ALL.map(|p| format!("{}: {}", p.name(), key_summary(p, app.key(p))));
    let list = List::new(items)
        .highlight_symbol("> ")
        .highlight_style(Style::new().fg(ACCENT).bold())
        .block(panel().title(" IAs "));
    let mut state = ListState::default().with_selected(Some(provider.index()));
    frame.render_stateful_widget(list, providers, &mut state);

    let block = panel()
        .title(if provider == Provider::Codex {
            " Codex no necesita clave: pulsa Intro para comprobarlo ".into()
        } else {
            format!(" Clave de {}: pégala y pulsa Intro ", provider.name())
        })
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(input);
    let typed = app.key_input.text().chars().count();
    let shown = typed.min(usize::from(inner.width.saturating_sub(1)));
    frame.render_widget(Paragraph::new("•".repeat(shown)).block(block), input);
    set_cursor(frame, app, inner, 0, shown);

    let mut lines = vec![
        Line::from(format!("Consigue la clave en {}", provider.key_url())),
        "Se guarda en el Administrador de credenciales de Windows.".into(),
        "".into(),
    ];
    match &app.state.lock {
        Some(reason) => {
            lines.push(Line::from(
                format!("OPENROUTER BLOQUEADO: {reason}.").red().bold(),
            ));
            lines.push("Revisa tu cuenta en openrouter.ai/activity.".into());
            lines.push("Si todo está bien, escribe /unlock en el chat.".into());
        }
        None => lines.push("Protección contra pagos: activa.".green().into()),
    }
    lines.push("NVIDIA y Groq no publican precios: no les añadas tarjeta.".into());
    let models = app.available_models().count();
    lines.push(format!("Modelos gratuitos disponibles: {models}").into());
    let content = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(content.block(panel().title(" Estado ")), info);
}

fn draw_picker(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let height = (app.available_models().count() as u16 + 2).min(area.height.saturating_sub(2));
    let [area] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [area] = Layout::horizontal([Constraint::Percentage(80)])
        .flex(Flex::Center)
        .areas(area);
    let items = app.available_models().map(|model| {
        let name = format!("{:<10}  {}", model.provider.name(), model.name);
        match model.context {
            Some(context) => format!("{name}  ·  contexto {}k", context / 1000),
            None => name,
        }
    });
    let list = List::new(items)
        .highlight_symbol("> ")
        .highlight_style(Style::new().fg(ACCENT).bold())
        .block(panel().title(" Modelos gratuitos "));
    let mut state = ListState::default().with_selected(app.picker);
    frame.render_widget(Clear, area);
    frame.render_stateful_widget(list, area, &mut state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::Msg,
        chats::{Entry, Summary},
        provider::{Limits, Message, Model},
        store::State,
        usage::History,
    };
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        terminal.backend().to_string()
    }

    fn app() -> App {
        let mut app = App::new(State::default(), History::default());
        let model = Model {
            provider: Provider::OpenRouter,
            id: "a/b:free".into(),
            name: "Modelo B".into(),
            context: Some(128_000),
        };
        app.handle(Msg::Models(Provider::OpenRouter, Ok(vec![model])));
        app
    }

    fn reply(app: &mut App, content: String) {
        app.entries.push(Entry {
            message: Message::new(Role::Assistant, content),
            note: None,
        });
    }

    #[test]
    fn shows_every_tab() {
        let mut app = app();
        for (tab, text) in [
            (Tab::Chat, "Escribe tu pregunta"),
            (Tab::Usage, "Contado por Brisa: hoy"),
            (Tab::Settings, "Protección contra pagos: activa"),
            (Tab::Chats, "Aún no hay charlas"),
        ] {
            app.tab = tab;
            assert!(render(&mut app, 100, 24).contains(text));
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
    fn chats_show_their_folder() {
        let mut app = app();
        app.project = r"C:\actual".into();
        assert!(render(&mut app, 80, 20).contains(r"Carpeta: C:\actual"));
        app.tab = Tab::Chats;
        app.chat_id = Some("1".into());
        app.chats = vec![Summary {
            id: "1".into(),
            title: "Arregla el login".into(),
            folder: r"C:\web".into(),
            updated: 0,
            messages: 4,
        }];
        let screen = render(&mut app, 80, 20);
        for text in [
            "Arregla el login (abierta)",
            r"Carpeta: C:\web",
            "4 mensajes",
        ] {
            assert!(screen.contains(text), "{text}");
        }
    }

    #[test]
    fn welcome_shows_the_logo_and_slash_shows_the_commands() {
        let mut app = app();
        let screen = render(&mut app, 80, 30);
        assert!(screen.contains("█████▄") && screen.contains("╭──╮"));
        app.input.set("/".into());
        let screen = render(&mut app, 80, 30);
        for text in ["/model", "Elegir la IA", "/agent", "/exit"] {
            assert!(screen.contains(text), "{text}");
        }
    }

    #[test]
    fn tab_bar_marks_the_active_tab_and_explains_how_to_change() {
        let mut app = app();
        app.tab = Tab::Usage;
        let screen = render(&mut app, 80, 20);
        assert!(screen.contains("│ Usos │") && screen.contains("Tab para cambiar"));
        assert!(!screen.contains("│ Chat │") && !screen.contains("F1"));
        app.tab = Tab::Chat;
        assert!(render(&mut app, 80, 20).contains("OpenRouter · Modelo B"));
    }

    #[test]
    fn shows_long_times_in_minutes_and_hours() {
        assert_eq!(
            [59, 185, 3720].map(clock),
            ["59 s", "3 min 05 s", "1 h 02 min"]
        );
    }

    #[test]
    fn permission_shows_the_whole_command() {
        let mut app = app();
        let command = format!("{}\u{202e}borra", "echo hola\n".repeat(50));
        app.permission = Some(Permission::Tool(Action::Run(command)));
        let screen = render(&mut app, 80, 20);
        assert!(screen.contains("¿Permitir este comando?") && screen.contains("hay más abajo"));
        app.permission_scroll = 10_000;
        let screen = render(&mut app, 80, 20);
        assert!(screen.contains("\u{fffd}borra") && !screen.contains("hay más abajo"));
    }

    #[test]
    fn shows_the_proposed_changes() {
        let mut app = app();
        app.permission = Some(Permission::Tool(Action::Write(Change::sample(
            "a.txt",
            "uno\ndos\n",
            "uno\ntres\n",
        ))));
        let screen = render(&mut app, 80, 20);
        for text in [
            "Modifica a.txt",
            "- dos",
            "+ tres",
            "¿Permitir este cambio?",
        ] {
            assert!(screen.contains(text), "{text}");
        }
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
        app.keys[0] = KeyStatus::Valid(serde_json::from_value(info).unwrap());
        app.keys[2] = KeyStatus::Valid(KeyInfo::default());
        app.groq_limits = Some(Limits {
            limit: 100,
            remaining: 99,
            reset: "14m24s".into(),
        });
        app.tab = Tab::Usage;
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("3 de 50 (quedan 47)") && screen.contains("quedan 99 de 100"));
        app.state.lock = Some("coste".into());
        app.tab = Tab::Settings;
        assert!(render(&mut app, 100, 24).contains("BLOQUEADO: coste"));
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
