mod app;
mod ui;

use std::io;

use app::App;
use ratatui::{DefaultTerminal, crossterm::event};

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let result = run(&mut terminal);
    ratatui::restore();
    result
}

/// Espera bloqueada a cada evento y solo redibuja si algo ha cambiado,
/// de modo que en reposo no consume CPU.
fn run(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let mut app = App::default();
    terminal.draw(|frame| ui::draw(frame, &app))?;

    while !app.should_quit {
        if app.handle_event(&event::read()?) {
            terminal.draw(|frame| ui::draw(frame, &app))?;
        }
    }
    Ok(())
}
