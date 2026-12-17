// The panic hook is process-wide, but only a panic on the thread that owns
// the terminal restores it. A panic on the upload worker is caught there and
// sent back as the upload's failure, shown in the activity line while the
// TUI keeps running, so the hook must leave the terminal alone there; it
// records the message instead of printing it over the alternate screen
// (`take_worker_panic`).
//
// Mouse capture (TUI-SPEC section 9) is on while the dashboard owns the
// terminal and `tui.mouse` (or `M`) says so. Every way out (quit, error,
// panic, `$EDITOR`) goes through `leave`, which always turns it off, and
// `suspend_while` turns it back on afterwards.
//
// Capture asks only for clicks, drags and the wheel (`?1000`, `?1002`,
// SGR `?1006`), not for every pointer motion (`?1003`, which crossterm's
// `EnableMouseCapture` turns on). The app ignores motion, and a sweep of
// the pointer would otherwise queue kilobytes of reports: crossterm 0.29
// reads the tty in 1024-byte chunks and can split a report, and a split
// report swallows the next reply or key. For the same reason `leave`
// throws away input still queued, so reports never reach the shell or
// `$EDITOR`, and redraws never ask the terminal for the cursor position.

use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, Command};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;
use std::fmt;
use std::io::{self, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::thread::{self, ThreadId};
use std::time::Duration;

pub type Term = Terminal<CrosstermBackend<Stdout>>;

static PANIC_HOOK: Once = Once::new();

static UI_THREAD: OnceLock<ThreadId> = OnceLock::new();

// Only this thread's panics are recorded: arboard runs its own threads,
// whose panics must not be reported as an upload failure.
pub const WORKER_THREAD: &str = "gig-upload";

static WORKER_PANIC: Mutex<Option<String>> = Mutex::new(None);

static ENTERED: AtomicBool = AtomicBool::new(false);

// Kept across `$EDITOR`, so `suspend_while` turns capture back on.
static MOUSE: AtomicBool = AtomicBool::new(false);

pub fn enter() -> io::Result<Term> {
    install_panic_hook();
    #[cfg(unix)]
    SIGNALS.call_once(watch_signals);
    enable_raw_mode()?;
    // Bracketed paste: a paste arrives as one event, not as keystrokes that
    // would run actions (`s`, `x`) or submit a form on a newline.
    if let Err(e) = execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste) {
        let _ = disable_raw_mode();
        return Err(e);
    }
    ENTERED.store(true, Ordering::SeqCst);
    Terminal::new(CrosstermBackend::new(io::stdout())).inspect_err(|_| {
        let _ = leave();
    })
}

struct EnableMouse;

impl Command for EnableMouse {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("\x1b[?1000h\x1b[?1002h\x1b[?1006h")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        crossterm::event::EnableMouseCapture.execute_winapi()
    }
}

// Also `?1003` and `?1015`, which `EnableMouse` never sets: turning off a
// mode that is off is harmless, and the shell must get no reports at all.
struct DisableMouse;

impl Command for DisableMouse {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        crossterm::event::DisableMouseCapture.execute_winapi()
    }
}

// Safe to call more than once. Capture always goes off, so the shell gets
// its mouse back after a quit, an error or a panic. The escape codes go out
// even when raw mode cannot be left, and queued input (mouse reports, keys
// typed ahead) is thrown away so it never reaches the next reader of the
// terminal.
pub fn leave() -> io::Result<()> {
    leave_on(&mut io::stdout(), true)
}

// A second leave (the panic hook's, then the Guard's) sends nothing: a
// second `?1049l` outside the alternate screen moves the cursor back to
// where the dashboard started, and the shell then overwrites what was
// printed since (the panic message).
fn leave_on(out: &mut impl Write, drain: bool) -> io::Result<()> {
    let was_entered = ENTERED.swap(false, Ordering::SeqCst);
    if !was_entered {
        return disable_raw_mode();
    }
    let written = execute!(
        out,
        DisableMouse,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );
    if drain {
        discard_input();
    }
    let raw = disable_raw_mode();
    written.and(raw)
}

#[cfg(unix)]
static SIGNALS: Once = Once::new();

// SIGTERM and friends end the process without unwinding, so the Guard
// never runs: the terminal is given back here, then the process exits as
// the signal would have ended it. Raw mode turns Ctrl+C into a key, so a
// SIGINT only comes from outside (kill). The UI thread may be inside
// crossterm's poll, which holds its reader, so input is flushed with
// tcflush instead of drained through crossterm.
#[cfg(unix)]
fn watch_signals() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGHUP, SIGINT, SIGQUIT])
    else {
        return;
    };
    let _ = thread::Builder::new()
        .name("gig-signals".into())
        .spawn(move || {
            if let Some(sig) = signals.forever().next() {
                let _ = leave_on(&mut io::stdout(), false);
                // SAFETY: tcflush only reads its two integer arguments.
                unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) };
                std::process::exit(128 + sig);
            }
        });
}

// Reports already on their way when the terminal was told to stop are read
// until the input has been quiet for a moment, and bytes crossterm left in
// the tty are made readable with `nudge`, so a report it had only half read
// is completed and dropped rather than left in crossterm's parser, where it
// would eat the first keys typed after `$EDITOR`.
fn discard_input() {
    let started = std::time::Instant::now();
    for _ in 0..64 {
        if started.elapsed() > DRAIN_MAX {
            break;
        }
        // What crossterm has already parsed.
        for _ in 0..4096 {
            match crossterm::event::poll(Duration::ZERO) {
                Ok(true) if crossterm::event::read().is_ok() => {}
                _ => break,
            }
        }
        let quiet = if ask_status_if_pending() {
            DRAIN_REPLY
        } else {
            DRAIN_QUIET
        };
        if !matches!(crossterm::event::poll(quiet), Ok(true)) {
            break;
        }
    }
    #[cfg(unix)]
    // SAFETY: tcflush only reads its two integer arguments; on a stdin that
    // is not a terminal it fails with ENOTTY, which is ignored.
    unsafe {
        libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
    }
}

// A nudge's reply may take longer than a quiet gap, and `DRAIN_MAX` caps
// the drain however much keeps arriving, so a chatty terminal cannot hold
// up a quit.
const DRAIN_QUIET: Duration = Duration::from_millis(30);
const DRAIN_REPLY: Duration = Duration::from_millis(100);
const DRAIN_MAX: Duration = Duration::from_millis(500);

#[cfg(unix)]
fn pending_input() -> usize {
    let mut n: libc::c_int = 0;
    // SAFETY: FIONREAD writes one c_int through the pointer, which points
    // at a live local.
    let ok = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::FIONREAD, &mut n) } == 0;
    if ok {
        usize::try_from(n).unwrap_or(0)
    } else {
        0
    }
}

// crossterm 0.29 reads the tty only when new input arrives (its epoll is
// edge-triggered) and stops after the first 1024-byte chunk that holds an
// event, so the rest of a larger burst waits in the tty until the next key
// arrives. When bytes are waiting there, ask the terminal where its cursor
// is (`CSI 6 n`): the reply is new input, so crossterm reads again. The
// reply must parse to something: crossterm's read loop only returns once a
// chunk yields an event, and the tty is a blocking fd, so a reply that
// parses to nothing (`CSI 5 n`'s) would leave it blocked in `read` until
// the next key. A cursor report is an internal crossterm event that
// `event::read` never returns.
pub fn nudge() -> bool {
    ENTERED.load(Ordering::SeqCst) && ask_status_if_pending()
}

// `leave` drains after it has cleared `ENTERED`, so it needs `nudge`
// without that check.
fn ask_status_if_pending() -> bool {
    #[cfg(unix)]
    if pending_input() > 0 {
        let mut out = io::stdout();
        return out.write_all(b"\x1b[6n").and_then(|_| out.flush()).is_ok();
    }
    false
}

// Not `Terminal::clear`: it asks the terminal for the cursor position, and
// a reply that arrives inside a split mouse report is never recognised, so
// the dashboard would wait for it. The resize makes the next draw repaint
// every cell.
pub fn full_clear(term: &mut Term) -> io::Result<()> {
    let size = term.size()?;
    term.resize(Rect::new(0, 0, size.width, size.height))?;
    io::stdout().flush()
}

// Outside the dashboard (tests, before `enter`) only the wish is recorded,
// so no escape codes reach a pipe.
pub fn set_mouse(on: bool) -> io::Result<()> {
    MOUSE.store(on, Ordering::SeqCst);
    if !ENTERED.load(Ordering::SeqCst) {
        return Ok(());
    }
    if on {
        execute!(io::stdout(), EnableMouse)
    } else {
        execute!(io::stdout(), DisableMouse)
    }
}

pub fn mouse() -> bool {
    MOUSE.load(Ordering::SeqCst)
}

// The editor gets the mouse too; capture comes back with the dashboard.
pub fn suspend_while<T>(term: &mut Term, f: impl FnOnce() -> T) -> io::Result<T> {
    leave()?;
    let out = f();
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    ENTERED.store(true, Ordering::SeqCst);
    if mouse() {
        execute!(io::stdout(), EnableMouse)?;
    }
    full_clear(term)?;
    Ok(out)
}

// Only while the dashboard holds the terminal in raw mode and crossterm is
// not reading input: crossterm would take the reply as keys.
pub fn background() -> Option<crate::theme::Appearance> {
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    crate::theme::detect_background(&tty, crate::theme::BACKGROUND_TIMEOUT)
}

// A background reply that arrives after `background` stopped waiting is
// parsed by crossterm as keys: `ESC ]` as Alt+], then the colour's text
// (`11;rgb:1e1e/…`, where `1`, `r` and `e` are commands) up to the
// terminator, `ESC \` (Alt+\) or BEL (Ctrl+G). Those keys are dropped; a
// reply is a burst, so a pause ends it too.
#[derive(Debug, Default)]
pub struct LateReply {
    until: Option<std::time::Instant>,
}

const REPLY_BURST: Duration = Duration::from_millis(200);

impl LateReply {
    pub fn swallow(&mut self, key: &crossterm::event::KeyEvent, now: std::time::Instant) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if alt && key.code == KeyCode::Char(']') {
            self.until = now.checked_add(REPLY_BURST);
            return true;
        }
        match self.until {
            Some(t) if now < t => {
                let end = (alt && key.code == KeyCode::Char('\\'))
                    || (ctrl && key.code == KeyCode::Char('g'));
                self.until = if end {
                    None
                } else {
                    now.checked_add(REPLY_BURST)
                };
                true
            }
            _ => {
                self.until = None;
                false
            }
        }
    }
}

// A drop guard, so early returns and errors restore the terminal too.
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = leave();
    }
}

pub fn take_worker_panic() -> Option<String> {
    WORKER_PANIC.lock().ok()?.take()
}

// The payload alone: the hook's Display adds `panicked at <file>:<line>`,
// which pushes the message off a narrow result line.
fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    info.payload_as_str()
        .map(str::to_string)
        .unwrap_or_else(|| info.to_string())
}

// Public for its own test binary: the hook is process-wide and silences
// other threads' panics, which a shared test binary needs to see.
pub fn install_panic_hook() {
    let _ = UI_THREAD.set(thread::current().id());
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let on_ui_thread = UI_THREAD.get() == Some(&thread::current().id());
            if on_ui_thread {
                let _ = leave();
                previous(info);
            } else if thread::current().name() == Some(WORKER_THREAD) {
                if let Ok(mut slot) = WORKER_PANIC.lock() {
                    *slot = Some(panic_message(info));
                }
            }
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_when_not_entered_sends_nothing() {
        assert!(!ENTERED.load(Ordering::SeqCst), "tests never enter");
        let mut out = Vec::new();
        let _ = leave_on(&mut out, false);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn a_late_background_reply_never_acts_as_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let key = |c: char, m: KeyModifiers| KeyEvent::new(KeyCode::Char(c), m);
        let none = KeyModifiers::NONE;
        let start = std::time::Instant::now();
        let mut late = LateReply::default();
        let mut reply = vec![key(']', KeyModifiers::ALT)];
        reply.extend("11;rgb:1e1e/1e1e/2e2e".chars().map(|c| key(c, none)));
        reply.push(key('\\', KeyModifiers::ALT));
        for k in &reply {
            assert!(late.swallow(k, start), "{k:?}");
        }
        assert!(!late.swallow(&key('q', none), start));
        // BEL ends one too.
        assert!(late.swallow(&key(']', KeyModifiers::ALT), start));
        assert!(late.swallow(&key('1', none), start));
        assert!(late.swallow(&key('g', KeyModifiers::CONTROL), start));
        assert!(!late.swallow(&key('e', none), start));
        // A reply cut short ends with a pause.
        assert!(late.swallow(&key(']', KeyModifiers::ALT), start));
        assert!(!late.swallow(&key('r', none), start + Duration::from_secs(1)));
    }
}
