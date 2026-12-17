// Copying a link (TUI-SPEC section 6): the system clipboard through arboard
// (Wayland data control, X11), else the terminal's own clipboard through
// OSC 52, which also reaches the local clipboard over SSH. A terminal that
// ignores OSC 52 cannot say so, so only a failed write counts as not copied.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copied {
    Clipboard,
    Osc52,
}

impl Copied {
    pub fn words(self) -> &'static str {
        match self {
            Copied::Clipboard => "copied",
            Copied::Osc52 => "copied via OSC 52",
        }
    }
}

#[derive(Default)]
pub struct Clipboard {
    // Created on first copy and kept: on X11 the copied text lives only as
    // long as this handle. `Err` remembers that there is no system
    // clipboard, so it is not asked again for every copy.
    system: Option<std::result::Result<arboard::Clipboard, String>>,
}

impl Clipboard {
    pub fn copy(&mut self, text: &str, terminal: &mut impl Write) -> std::io::Result<Copied> {
        let system = self
            .system
            .get_or_insert_with(|| arboard::Clipboard::new().map_err(|e| e.to_string()));
        if let Ok(c) = system {
            if c.set_text(text).is_ok() {
                return Ok(Copied::Clipboard);
            }
        }
        terminal.write_all(osc52(text).as_bytes())?;
        terminal.flush()?;
        Ok(Copied::Osc52)
    }
}

// BEL ends it rather than ST: every terminal with OSC 52 takes BEL, and
// tmux passes it on unchanged.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", STANDARD.encode(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc52_carries_the_link_in_base64_for_the_clipboard_selection() {
        assert_eq!(
            osc52("https://go.test/abc"),
            "\x1b]52;c;aHR0cHM6Ly9nby50ZXN0L2FiYw==\x07"
        );
        assert_eq!(
            osc52("https://pan.baidu.com/s/1abc?pwd=x7k2"),
            "\x1b]52;c;aHR0cHM6Ly9wYW4uYmFpZHUuY29tL3MvMWFiYz9wd2Q9eDdrMg==\x07"
        );
    }

    // A clipboard known to be missing, so the test never touches the
    // real one.
    fn without_system() -> Clipboard {
        Clipboard {
            system: Some(Err("no display".into())),
        }
    }

    #[test]
    fn without_a_system_clipboard_the_terminal_gets_osc52() {
        let mut out = Vec::new();
        let got = without_system()
            .copy("https://go.test/abc", &mut out)
            .unwrap();
        assert_eq!(got, Copied::Osc52);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            osc52("https://go.test/abc")
        );
        assert_eq!(got.words(), "copied via OSC 52");
    }

    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_write_is_not_copied() {
        assert!(without_system().copy("x", &mut Broken).is_err());
    }
}
