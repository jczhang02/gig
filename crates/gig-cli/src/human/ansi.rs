//! Styled lines to a string: SGR escapes when colour is on, plain text
//! otherwise. Foreground colour, bold and underline are used (TUI-DESIGN.md
//! section 3); a background only under a chip, so the terminal keeps its
//! own everywhere else.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;

pub fn to_string(lines: &[Line<'_>], color: bool) -> String {
    let mut out = String::new();
    for line in lines {
        for span in &line.spans {
            let style = line.style.patch(span.style);
            let sgr = if color { sgr(style) } else { String::new() };
            // Every view prints stored fields; sanitising here means none
            // can forget to.
            let text = gig_tui::text::printable(&span.content);
            if sgr.is_empty() {
                out.push_str(&text);
            } else {
                out.push_str(&format!("\x1b[{sgr}m{text}\x1b[0m"));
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
    if let Some(fg) = style.fg.and_then(|c| colour_code(c, Layer::Fg)) {
        codes.push(fg);
    }
    if let Some(bg) = style.bg.and_then(|c| colour_code(c, Layer::Bg)) {
        codes.push(bg);
    }
    codes.join(";")
}

#[derive(Clone, Copy)]
enum Layer {
    Fg,
    Bg,
}

fn colour_code(c: Color, layer: Layer) -> Option<String> {
    // SGR numbers background colours 10 above their foreground twins.
    let (extended, base) = match layer {
        Layer::Fg => (38, 0),
        Layer::Bg => (48, 10),
    };
    let named = |n: u8| Some((n + base).to_string());
    match c {
        Color::Reset => None,
        Color::Rgb(r, g, b) => Some(format!("{extended};2;{r};{g};{b}")),
        Color::Indexed(i) => Some(format!("{extended};5;{i}")),
        Color::Black => named(30),
        Color::Red => named(31),
        Color::Green => named(32),
        Color::Yellow => named(33),
        Color::Blue => named(34),
        Color::Magenta => named(35),
        Color::Cyan => named(36),
        Color::Gray => named(37),
        Color::DarkGray => named(90),
        Color::LightRed => named(91),
        Color::LightGreen => named(92),
        Color::LightYellow => named(93),
        Color::LightBlue => named(94),
        Color::LightMagenta => named(95),
        Color::LightCyan => named(96),
        Color::White => named(97),
    }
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
    fn a_chip_carries_its_background() {
        let line = Line::from(Span::styled(
            " paid ",
            Style::new().fg(Color::Rgb(1, 2, 3)).bg(Color::Rgb(4, 5, 6)),
        ));
        assert_eq!(
            to_string(&[line], true),
            "\x1b[38;2;1;2;3;48;2;4;5;6m paid \x1b[0m\n"
        );
        let indexed = Line::from(Span::styled(
            "x",
            Style::new().fg(Color::DarkGray).bg(Color::Indexed(236)),
        ));
        assert_eq!(to_string(&[indexed], true), "\x1b[90;48;5;236mx\x1b[0m\n");
    }

    #[test]
    fn reset_colour_emits_nothing() {
        let line = Line::from(Span::styled("z", Style::new().fg(Color::Reset)));
        assert_eq!(to_string(&[line], true), "z\n");
    }

    #[test]
    fn stored_text_cannot_drive_the_terminal() {
        use ratatui::text::Span;
        let hostile = "x\x1b]0;PWNED\x07\x1b[2J\x1b[?1049h\u{202e}evil\u{2066}y\u{200b}z";
        let line = Line::from(vec![
            Span::styled(hostile, Style::default().fg(Color::Rgb(1, 2, 3))),
            Span::raw(" /mnt/\x1b[2Jm"),
        ]);
        for color in [true, false] {
            let out = to_string(std::slice::from_ref(&line), color);
            let body = out.replace("\x1b[38;2;1;2;3m", "").replace("\x1b[0m", "");
            assert!(!body.contains('\x1b'), "{out:?}");
            assert!(!body.contains('\x07'), "{out:?}");
            for c in ['\u{202e}', '\u{2066}', '\u{200b}'] {
                assert!(!body.contains(c), "{c:?} in {out:?}");
            }
            assert!(body.contains("evil"), "{out:?}");
        }
    }
}
