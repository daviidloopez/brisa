//! Logotipo de la pantalla de inicio. Es fijo: animarlo gastaría CPU.

use ratatui::{
    style::{Color, Stylize},
    text::{Line, Span},
};

/// Tres rachas de viento.
const WIND: [&str; 5] = [
    "        ╭──╮  ",
    "  ──────╯  │  ",
    "───────────╯  ",
    "    ───────╮  ",
    "         ╰─╯  ",
];

/// Cada fila se desplaza un poco, como si el viento inclinara las letras.
const LETTERS: [&str; 5] = [
    "    █████▄  █████▄  ██  ▄█████   ▄██▄ ",
    "   ██  ██  ██  ██  ██  ██      ██  ██",
    "  █████▀  █████▀  ██  ▀████▄  ██████ ",
    " ██  ██  ██ ▀█▄  ██      ██  ██  ██  ",
    "█████▀  ██  ██  ██  █████▀  ██  ██   ",
];

const START: (u8, u8, u8) = (150, 240, 225);
const END: (u8, u8, u8) = (85, 120, 255);

/// Logotipo que cabe en `width` columnas, con todas las líneas igual de anchas
/// para poder centrarlo.
pub fn lines(width: usize) -> Vec<Line<'static>> {
    let letters = LETTERS.iter().map(|row| row.to_string());
    let with_wind = WIND.iter().zip(LETTERS).map(|(w, l)| format!("{w}{l}"));
    let (small, large): (Vec<_>, Vec<_>) = (letters.collect(), with_wind.collect());
    for rows in [large, small] {
        let needed = rows.iter().map(|row| row.chars().count()).max();
        let needed = needed.unwrap_or(0);
        if needed <= width {
            return rows.iter().map(|row| gradient(row, needed)).collect();
        }
    }
    vec!["B R I S A".fg(color(0, 1)).bold().into()]
}

fn gradient(row: &str, width: usize) -> Line<'static> {
    format!("{row:<width$}")
        .chars()
        .enumerate()
        .map(|(column, c)| Span::from(c.to_string()).fg(color(column, width)))
        .collect()
}

fn color(column: usize, width: usize) -> Color {
    let mix = |from: u8, to: u8| {
        let (from, to) = (i64::from(from), i64::from(to));
        let step = (to - from) * column as i64 / width.max(1) as i64;
        u8::try_from(from + step).unwrap_or(u8::MAX)
    };
    Color::Rgb(
        mix(START.0, END.0),
        mix(START.1, END.1),
        mix(START.2, END.2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_fits_and_stays_aligned() {
        for (width, rows) in [(80, 5), (45, 5), (20, 1)] {
            let lines = lines(width);
            assert_eq!(lines.len(), rows);
            assert!(lines.iter().all(|line| line.width() == lines[0].width()));
            assert!(lines[0].width() <= width);
        }
    }
}
