use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Chat,
    Usage,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Chat, Tab::Usage, Tab::Settings];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Chat => "Chat",
            Tab::Usage => "Usos",
            Tab::Settings => "Ajustes",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    fn next(self) -> Tab {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn previous(self) -> Tab {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Default)]
pub struct App {
    pub tab: Tab,
    pub should_quit: bool,
}

impl App {
    /// Procesa un evento y devuelve `true` si hay que redibujar.
    pub fn handle_event(&mut self, event: &Event) -> bool {
        match event {
            Event::Resize(..) => true,
            // Windows también avisa al soltar la tecla; eso se ignora.
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            _ => false,
        }
    }

    fn handle_key(&mut self, key: &KeyEvent) -> bool {
        let before = self.tab;
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true;
            }
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Tab | KeyCode::Right => self.tab = self.tab.next(),
            KeyCode::BackTab | KeyCode::Left => self.tab = self.tab.previous(),
            KeyCode::Char('1') => self.tab = Tab::Chat,
            KeyCode::Char('2') => self.tab = Tab::Usage,
            KeyCode::Char('3') => self.tab = Tab::Settings,
            _ => {}
        }
        self.tab != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn tabs_wrap_in_both_directions() {
        let mut app = App::default();
        assert!(app.handle_event(&press(KeyCode::BackTab)));
        assert_eq!(app.tab, Tab::Settings);
        assert!(app.handle_event(&press(KeyCode::Tab)));
        assert_eq!(app.tab, Tab::Chat);
    }

    #[test]
    fn numbers_select_tabs() {
        let mut app = App::default();
        for (key, tab) in ['1', '2', '3'].into_iter().zip(Tab::ALL) {
            app.handle_event(&press(KeyCode::Char(key)));
            assert_eq!(app.tab, tab);
        }
    }

    #[test]
    fn does_not_redraw_when_nothing_changes() {
        let mut app = App::default();
        assert!(!app.handle_event(&press(KeyCode::Char('1'))));
        assert!(!app.handle_event(&press(KeyCode::Char('x'))));
        assert!(!app.handle_event(&Event::FocusGained));
    }

    #[test]
    fn ignores_key_release() {
        let mut app = App::default();
        let mut key = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        key.kind = KeyEventKind::Release;
        assert!(!app.handle_event(&Event::Key(key)));
        assert_eq!(app.tab, Tab::Chat);
    }

    #[test]
    fn q_and_ctrl_c_quit_but_plain_c_does_not() {
        let mut app = App::default();
        app.handle_event(&press(KeyCode::Char('c')));
        assert!(!app.should_quit);
        app.handle_event(&press(KeyCode::Char('q')));
        assert!(app.should_quit);

        let mut app = App::default();
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        app.handle_event(&Event::Key(ctrl_c));
        assert!(app.should_quit);
    }
}
