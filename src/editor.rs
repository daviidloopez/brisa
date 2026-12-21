use unicode_width::UnicodeWidthChar;

/// Caja de texto mínima: texto y posición del cursor (en bytes).
#[derive(Default)]
pub struct Editor {
    text: String,
    cursor: usize,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    pub fn insert(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn left(&mut self) {
        if let Some(c) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.left();
            self.text.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    /// Divide el texto en líneas de `width` columnas y devuelve también la
    /// fila y la columna del cursor.
    pub fn wrapped(&self, width: usize) -> (Vec<String>, usize, usize) {
        let width = width.max(2);
        let mut lines = vec![String::new()];
        let mut column = 0;
        let mut cursor = (0, 0);
        for (index, c) in self.text.char_indices() {
            let c = if c == '\t' { ' ' } else { c };
            let char_width = c.width().unwrap_or(0);
            if c != '\n' && column + char_width > width {
                lines.push(String::new());
                column = 0;
            }
            if index == self.cursor {
                cursor = (lines.len() - 1, column);
            }
            if c == '\n' {
                lines.push(String::new());
                column = 0;
            } else {
                lines.last_mut().expect("siempre hay una línea").push(c);
                column += char_width;
            }
        }
        if self.cursor == self.text.len() {
            if column >= width {
                lines.push(String::new());
                column = 0;
            }
            cursor = (lines.len() - 1, column);
        }
        (lines, cursor.0, cursor.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_accented_text_without_breaking_characters() {
        let mut editor = Editor::default();
        "año".chars().for_each(|c| editor.insert(c));
        editor.left();
        editor.backspace();
        editor.insert('n');
        assert_eq!(editor.text(), "ano");
        editor.home();
        editor.delete();
        assert_eq!(editor.take(), "no");
        editor.backspace();
        editor.delete();
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn wraps_lines_and_tracks_the_cursor() {
        let mut editor = Editor::default();
        editor.set("abcd\nef".into());
        assert_eq!(
            editor.wrapped(3),
            (vec!["abc".into(), "d".into(), "ef".into()], 2, 2)
        );
        editor.home();
        assert_eq!(editor.wrapped(3).1, 0);
    }
}
