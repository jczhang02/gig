// A pty's output as SVG: a small terminal that reads the SGR codes gig
// writes (TUI-DESIGN section 16) onto a cell grid, wraps at `cols` as a
// terminal does, and paints the grid with the fonts of the dashboard's
// shots (JetBrainsMono Nerd Font Mono, LXGW WenKai Mono).
use std::path::PathBuf;

// A terminal's own colours: what SGR 0 and 90 look like.
pub struct Terminal {
    pub name: &'static str,
    bg: &'static str,
    fg: &'static str,
    grey: &'static str,
}

pub const TERMINALS: [Terminal; 2] = [
    Terminal {
        name: "dark",
        bg: "#1d1f21",
        fg: "#c5c8c6",
        grey: "#808890",
    },
    Terminal {
        name: "light",
        bg: "#fafafa",
        fg: "#1d1f21",
        grey: "#767b80",
    },
];

#[derive(Clone, Default)]
struct Pen {
    fg: Option<String>,
    bg: Option<String>,
    bold: bool,
    underline: bool,
}

struct Cell {
    text: String,
    pen: Pen,
}

fn rgb(parts: &[&str]) -> Option<String> {
    let n: Vec<u8> = parts.iter().filter_map(|p| p.parse().ok()).collect();
    (n.len() == 3).then(|| format!("#{:02x}{:02x}{:02x}", n[0], n[1], n[2]))
}

fn apply(pen: &mut Pen, codes: &str, term: &Terminal) {
    let parts: Vec<&str> = codes.split(';').collect();
    let mut i = 0;
    while i < parts.len() {
        match parts[i] {
            "" | "0" => *pen = Pen::default(),
            "1" => pen.bold = true,
            "4" => pen.underline = true,
            "90" => pen.fg = Some(term.grey.to_string()),
            "38" if parts.get(i + 1) == Some(&"2") => {
                pen.fg = rgb(&parts[i + 2..(i + 5).min(parts.len())]);
                i += 4;
            }
            "48" if parts.get(i + 1) == Some(&"2") => {
                pen.bg = rgb(&parts[i + 2..(i + 5).min(parts.len())]);
                i += 4;
            }
            other => panic!("SGR {other} in {codes:?} is not one gig writes"),
        }
        i += 1;
    }
}

fn grid(out: &str, cols: usize, term: &Terminal) -> Vec<Vec<Option<Cell>>> {
    let mut rows: Vec<Vec<Option<Cell>>> = vec![Vec::new()];
    let mut pen = Pen::default();
    let mut chars = out.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                let codes: String = chars.by_ref().skip(1).take_while(|&c| c != 'm').collect();
                apply(&mut pen, &codes, term);
            }
            '\n' => rows.push(Vec::new()),
            c => {
                let w = gig_tui::text::width(&c.to_string()).max(1);
                if rows.last().unwrap().len() + w > cols {
                    rows.push(Vec::new());
                }
                let row = rows.last_mut().unwrap();
                row.push(Some(Cell {
                    text: c.to_string(),
                    pen: pen.clone(),
                }));
                // The right half of a wide glyph holds nothing.
                for _ in 1..w {
                    row.push(None);
                }
            }
        }
    }
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    rows
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const CELL_W: f32 = 9.0;
const CELL_H: f32 = 19.0;
const BASELINE: f32 = 14.5;
// A cell of margin around the screen, as a terminal window has.
const PAD: f32 = 9.0;

fn svg(out: &str, cols: u16, term: &Terminal) -> String {
    let rows = grid(out, usize::from(cols), term);
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{}' height='{}' font-family=\"JetBrainsMono Nerd Font Mono, LXGW WenKai Mono, monospace\" font-size='15'>\n<rect width='100%' height='100%' fill='{}'/>\n",
        f32::from(cols) * CELL_W + 2.0 * PAD,
        rows.len() as f32 * CELL_H + 2.0 * PAD,
        term.bg,
    );
    let mut texts = String::new();
    for (y, row) in rows.iter().enumerate() {
        let py = PAD + y as f32 * CELL_H;
        for (x, cell) in row.iter().enumerate() {
            let Some(cell) = cell else { continue };
            let px = PAD + x as f32 * CELL_W;
            let w = gig_tui::text::width(&cell.text).max(1) as f32;
            if let Some(bg) = &cell.pen.bg {
                s.push_str(&format!(
                    "<rect x='{px}' y='{py}' width='{}' height='{}' fill='{bg}'/>\n",
                    w * CELL_W + 0.5,
                    CELL_H + 0.5
                ));
            }
            if cell.text.trim().is_empty() {
                continue;
            }
            let fg = cell.pen.fg.as_deref().unwrap_or(term.fg);
            if cell.text == "\u{2514}" {
                // Drawn as lines, so the tree joins the text row.
                let (mx, my) = (px + CELL_W / 2.0, py + CELL_H / 2.0);
                texts.push_str(&format!(
                    "<path d='M {mx} {py} L {mx} {my} L {} {my}' fill='none' stroke='{fg}' stroke-width='1.2'/>\n",
                    px + CELL_W
                ));
                continue;
            }
            let mut attrs = format!("fill='{fg}'");
            if cell.pen.bold {
                attrs.push_str(" font-weight='bold'");
            }
            if cell.pen.underline {
                attrs.push_str(" text-decoration='underline'");
            }
            texts.push_str(&format!(
                "<text x='{px}' y='{}' {attrs}>{}</text>\n",
                py + BASELINE,
                esc(&cell.text)
            ));
        }
    }
    s.push_str(&texts);
    s.push_str("</svg>\n");
    s
}

fn dir() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join("cli-shots")
}

pub fn write(name: &str, out: &str, cols: u16, term: &Terminal) {
    let dir = dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.svg")), svg(out, cols, term)).unwrap();
}
