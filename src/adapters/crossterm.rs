//! The sole implementor of `port::Terminal`, backed by the `crossterm` crate.
//!
//! All backend-specific concerns live here: raw mode, the alternate screen,
//! mapping `crossterm`'s key events to the domain's [`Key`], and painting a
//! [`Frame`] to the real terminal (tabs, escape-sequence passthrough, Unicode
//! width, standout/underline attributes). `ui.rs` never sees any of this.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{read, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::style::{Attribute, Print, SetAttribute};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, size, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthChar;

use crate::matching::skip_escseq;
use crate::port::{Frame, Key, TermEvent, Terminal};

/// Tracks whether the terminal is currently in raw/alternate-screen mode, so
/// [`emergency_restore`] — called from a panic hook or signal handler, well
/// outside any `CrosstermTerminal` instance — knows whether there's anything
/// to undo and whether the alternate screen needs leaving.
static ENTERED: AtomicBool = AtomicBool::new(false);
static USE_ALT_SCREEN: AtomicBool = AtomicBool::new(false);

/// Best-effort restoration of the terminal to normal (cooked) mode: leaves
/// the alternate screen if it was entered, shows the cursor, and disables
/// raw mode. Safe to call from a panic hook or signal handler — idempotent,
/// and every step ignores its own errors so one failure can't stop the rest
/// from running.
pub fn emergency_restore() {
    if !ENTERED.swap(false, Ordering::SeqCst) {
        return;
    }
    // Restoration escapes go to the tty directly, not stdout — same reason
    // as `CrosstermTerminal` itself (see its doc comment).
    if let Ok(mut out) = OpenOptions::new().write(true).open("/dev/tty") {
        let _ = execute!(out, MoveTo(0, 0), Clear(ClearType::All), Show);
        if USE_ALT_SCREEN.load(Ordering::SeqCst) {
            let _ = execute!(out, LeaveAlternateScreen);
        }
    }
    let _ = disable_raw_mode();
}

/// Spawn a background thread that restores the terminal and exits if the
/// process receives `SIGTERM` or `SIGHUP` (e.g. the controlling terminal
/// closing, or an external `kill`) while the UI is running. `SIGINT`
/// (Ctrl+C) needs no such handling: raw mode disables `ISIG`, so it already
/// arrives as an ordinary key event handled by `ui::handle_key`.
pub fn install_signal_handler() -> io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGTERM};
    use signal_hook::iterator::Signals;

    let mut signals = Signals::new([SIGTERM, SIGHUP])?;
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            emergency_restore();
            std::process::exit(130);
        }
    });
    Ok(())
}

pub struct CrosstermTerminal<W: Write> {
    out: W,
    use_alternate_screen: bool,
}

impl CrosstermTerminal<File> {
    /// Rendering writes to `/dev/tty` directly, not `stdout` — `pick`'s
    /// actual output (the selected choice) is meant to be piped into
    /// another command, and if rendering escape codes went to stdout too,
    /// they'd land in that pipe right alongside the real result.
    pub fn new(use_alternate_screen: bool) -> io::Result<Self> {
        let tty = OpenOptions::new().write(true).open("/dev/tty")?;
        Ok(CrosstermTerminal {
            out: tty,
            use_alternate_screen,
        })
    }
}

impl<W: Write> Terminal for CrosstermTerminal<W> {
    fn enter(&mut self) -> io::Result<()> {
        enable_raw_mode()?;
        if self.use_alternate_screen {
            execute!(self.out, EnterAlternateScreen)?;
        }
        USE_ALT_SCREEN.store(self.use_alternate_screen, Ordering::SeqCst);
        ENTERED.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn leave(&mut self) -> io::Result<()> {
        ENTERED.store(false, Ordering::SeqCst);
        execute!(self.out, MoveTo(0, 0), Clear(ClearType::All), Show)?;
        if self.use_alternate_screen {
            execute!(self.out, LeaveAlternateScreen)?;
        }
        disable_raw_mode()
    }

    fn size(&self) -> io::Result<(u16, u16)> {
        size()
    }

    fn next_event(&mut self) -> io::Result<TermEvent> {
        loop {
            match read()? {
                Event::Resize(cols, rows) => return Ok(TermEvent::Resize(cols, rows)),
                Event::Key(key) => return Ok(TermEvent::Key(map_key(key))),
                _ => continue,
            }
        }
    }

    fn draw(&mut self, frame: &Frame) -> io::Result<()> {
        let (columns, _) = size()?;

        queue!(self.out, Hide, MoveTo(0, 0))?;

        let xscroll = if frame.query_cursor as u16 >= columns {
            (frame.query_cursor + 1 - columns as usize).min(frame.query.len())
        } else {
            0
        };
        print_line(&mut self.out, &frame.query[xscroll..], columns, false, None)?;

        for (row, line) in frame.lines.iter().enumerate() {
            queue!(self.out, MoveTo(0, row as u16 + 1))?;
            print_line(
                &mut self.out,
                line.chars,
                columns,
                line.standout,
                line.match_range,
            )?;
        }

        let cursor_col = (frame.query_cursor - xscroll).min(columns as usize) as u16;
        queue!(self.out, MoveTo(cursor_col, 0), Show)?;
        self.out.flush()
    }
}

/// Map a `crossterm` key event to the domain's [`Key`]. Anything not
/// recognized (including bare `Char` with unhandled modifiers) becomes
/// `Key::Unknown`.
fn map_key(key: KeyEvent) -> Key {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    match key.code {
        KeyCode::Enter if alt => Key::AltEnter,
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Char('c') if ctrl => Key::CtrlC,
        KeyCode::Char('z') if ctrl => Key::CtrlZ,
        KeyCode::Char('d') if ctrl => Key::Delete,
        KeyCode::Char('u') if ctrl => Key::CtrlU,
        KeyCode::Char('k') if ctrl => Key::CtrlK,
        KeyCode::Char('l') if ctrl => Key::CtrlL,
        KeyCode::Char('o') if ctrl => Key::CtrlO,
        KeyCode::Char('w') if ctrl => Key::CtrlW,
        KeyCode::Char('a') if ctrl => Key::CtrlA,
        KeyCode::Char('e') if ctrl => Key::CtrlE,
        KeyCode::Char('n') if ctrl => Key::Down,
        KeyCode::Char('p') if ctrl => Key::Up,
        KeyCode::Char('f') if ctrl => Key::Right,
        KeyCode::Char('b') if ctrl => Key::Left,
        KeyCode::Char(c) if !ctrl && !alt => Key::Char(c),
        _ => Key::Unknown,
    }
}

fn print_line(
    out: &mut impl Write,
    chars: &[char],
    width: u16,
    standout: bool,
    match_range: Option<(usize, usize)>,
) -> io::Result<()> {
    if standout {
        queue!(out, SetAttribute(Attribute::Reverse))?;
    }

    let mut col: u32 = 0;
    let mut i = 0usize;
    let mut underlined = false;
    while col < width as u32 {
        if let Some((s, e)) = match_range {
            if i == s && !underlined {
                queue!(out, SetAttribute(Attribute::Underlined))?;
                underlined = true;
            } else if i == e && underlined {
                queue!(out, SetAttribute(Attribute::NoUnderline))?;
                underlined = false;
            }
        }
        if i >= chars.len() {
            break;
        }

        let c = chars[i];
        if c == '\t' {
            let w = 8 - (col & 7);
            if col + w > width as u32 {
                break;
            }
            for _ in 0..w {
                queue!(out, Print(' '))?;
            }
            col += w;
            i += 1;
            continue;
        }

        if c == '\u{1b}' {
            if let Some(len) = skip_escseq(chars, i) {
                let seq: String = chars[i..i + len].iter().collect();
                queue!(out, Print(seq))?;
                i += len;
                continue;
            }
        }

        let w = UnicodeWidthChar::width(c).unwrap_or(0) as u32;
        if col + w > width as u32 {
            break;
        }
        col += w;
        queue!(out, Print(c))?;
        i += 1;
    }

    if underlined {
        queue!(out, SetAttribute(Attribute::NoUnderline))?;
    }
    for _ in col..width as u32 {
        queue!(out, Print(' '))?;
    }
    if standout {
        queue!(out, SetAttribute(Attribute::Reset))?;
    }
    Ok(())
}
