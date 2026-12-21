use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style, Stylize},
    widgets::{Block, Paragraph, Tabs, Wrap},
};

use crate::app::{App, Tab};

const ACCENT: Color = Color::Cyan;

pub fn draw(frame: &mut Frame, app: &App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    let titles = Tab::ALL.map(|tab| format!("{} {}", tab.index() + 1, tab.title()));
    let tabs = Tabs::new(titles)
        .select(app.tab.index())
        .highlight_style(Style::new().fg(ACCENT).bold())
        .block(Block::bordered().title(" Brisa ".bold()));
    frame.render_widget(tabs, header);

    let content = Paragraph::new(placeholder(app.tab))
        .wrap(Wrap { trim: true })
        .block(Block::bordered().title(format!(" {} ", app.tab.title())));
    frame.render_widget(content, body);

    let help = " Tab/flechas: cambiar pestaña · 1-3: ir a pestaña · q: salir";
    frame.render_widget(Paragraph::new(help).dark_gray(), footer);
}

fn placeholder(tab: Tab) -> &'static str {
    match tab {
        Tab::Chat => "Todavía no hay ninguna IA conectada. OpenRouter llegará en la fase 2.",
        Tab::Usage => "Aquí verás el uso diario y semanal de cada IA. Llegará en la fase 3.",
        Tab::Settings => "Aquí añadirás las claves de cada IA. Llegará en la fase 2.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn render(tab: Tab, width: u16, height: u16) -> String {
        let app = App {
            tab,
            ..App::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn shows_all_tabs_and_the_selected_content() {
        for (tab, text) in [
            (Tab::Chat, "ninguna IA conectada"),
            (Tab::Usage, "uso diario y semanal"),
            (Tab::Settings, "claves de cada IA"),
        ] {
            let screen = render(tab, 90, 12);
            for title in Tab::ALL.map(Tab::title) {
                assert!(screen.contains(title));
            }
            assert!(screen.contains(text));
        }
    }

    #[test]
    fn survives_tiny_windows() {
        for (width, height) in [(1, 1), (5, 2), (20, 4)] {
            render(Tab::Chat, width, height);
        }
    }
}
