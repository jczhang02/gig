//! Styled lines to a string: SGR escapes when colour is on, plain text
//! otherwise. Only foreground colour, bold, italic and underline are used
//! (TUI-DESIGN.md section 3); the terminal keeps its own background.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;

pub fn to_string(lines: &[Line<'_>], color: bool) -> String {
    let mut out = String::new();
    for line in lines {
        for span in &line.spans {
            let style = line.style.patch(span.style);
            let sgr = if color { sgr(style) } else { String::new() };
            if sgr.is_empty() {
                out.push_str(&span.content);
            } else {
                out.push_str(&format!("\x1b[{sgr}m{}\x1b[0m", span.content));
            }
        }
        // No trailing spaces from padded cells.
        let trimmed = out.trim_end_matches(' ').len();
        out.truncate(trimmed);
        out.push('\n');
    }
    out
}

fn sgr(style: Style) -> String {
    let mut codes: Vec<String> = Vec::new();
    let m = style.add_modifier;
    if m.contains(Modifier::BOLD) {
        codes.push("1".into());
    }
    if m.contains(Modifier::ITALIC) {
        codes.push("3".into());
    }
    if m.contains(Modifier::UNDERLINED) {
        codes.push("4".into());
    }
    if let Some(fg) = style.fg.and_then(fg_code) {
        codes.push(fg);
    }
    codes.join(";")
}

fn fg_code(c: Color) -> Option<String> {
    Some(match c {
        Color::Reset => return None,
        Color::Rgb(r, g, b) => format!("38;2;{r};{g};{b}"),
        Color::Indexed(i) => format!("38;5;{i}"),
        Color::Black => "30".into(),
        Color::Red => "31".into(),
        Color::Green => "32".into(),
        Color::Yellow => "33".into(),
        Color::Blue => "34".into(),
        Color::Magenta => "35".into(),
        Color::Cyan => "36".into(),
        Color::Gray => "37".into(),
        Color::DarkGray => "90".into(),
        Color::LightRed => "91".into(),
        Color::LightGreen => "92".into(),
        Color::LightYellow => "93".into(),
        Color::LightBlue => "94".into(),
        Color::LightMagenta => "95".into(),
        Color::LightCyan => "96".into(),
        Color::White => "97".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Span;

    #[test]
    fn plain_drops_styles_and_trailing_spaces() {
        let line = Line::from(vec![
            Span::styled("a", Style::new().fg(Color::Red)),
            Span::raw("   "),
        ]);
        assert_eq!(to_string(&[line], false), "a\n");
    }

    #[test]
    fn colour_wraps_each_styled_span() {
        let line = Line::from(vec![
            Span::styled(
                "x",
                Style::new()
                    .fg(Color::Rgb(1, 2, 3))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" y"),
        ]);
        assert_eq!(to_string(&[line], true), "\x1b[1;38;2;1;2;3mx\x1b[0m y\n");
    }

    #[test]
    fn reset_colour_emits_nothing() {
        let line = Line::from(Span::styled("z", Style::new().fg(Color::Reset)));
        assert_eq!(to_string(&[line], true), "z\n");
    }
}
