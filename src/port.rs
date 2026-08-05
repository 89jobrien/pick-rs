//! The `Terminal` port: everything the UI state machine needs from a
//! terminal, expressed without any reference to a specific backend crate.
//!
//! `ui.rs` (the domain layer) depends only on this trait. `adapters::crossterm`
//! is the sole implementor, so swapping backends — or substituting a fake for
//! testing the state machine — means writing a new adapter, not touching
//! `ui.rs`.

use std::io;

/// A single logical keypress, already resolved from whatever raw
/// modifiers/escape-sequences the backend received. Mirrors the C
/// implementation's `enum key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    AltEnter,
    Backspace,
    Delete,
    CtrlA,
    CtrlC,
    CtrlE,
    CtrlK,
    CtrlL,
    CtrlO,
    CtrlU,
    CtrlW,
    CtrlZ,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Char(char),
    Unknown,
}

/// Something the terminal backend can hand back from a blocking read.
#[derive(Debug, Clone, Copy)]
pub enum TermEvent {
    Key(Key),
    /// New (columns, rows). `ui.rs` currently only needs the row count, but
    /// both are kept for symmetry with [`Terminal::size`].
    #[allow(dead_code)]
    Resize(u16, u16),
}

/// One line of the choice list, in a form the backend can render without
/// needing to know anything about `Choice` or the matching algorithm.
pub struct Line<'a> {
    pub chars: &'a [char],
    pub standout: bool,
    pub match_range: Option<(usize, usize)>,
}

/// Everything needed to paint one frame: the query line (with cursor
/// position) and as many choice lines as fit.
pub struct Frame<'a> {
    pub query: &'a [char],
    pub query_cursor: usize,
    pub lines: Vec<Line<'a>>,
}

/// Port for terminal I/O. The domain (`ui.rs`) is generic over this trait;
/// infrastructure (`adapters::crossterm`) provides the implementation.
pub trait Terminal {
    /// Put the terminal into the state the UI needs (raw mode, optionally
    /// the alternate screen) — mirrors `tty_init`.
    fn enter(&mut self) -> io::Result<()>;

    /// Undo `enter`, restoring the terminal to how the caller left it —
    /// mirrors `tty_restore`.
    fn leave(&mut self) -> io::Result<()>;

    /// Current (columns, rows).
    fn size(&self) -> io::Result<(u16, u16)>;

    /// Block until the next key press or resize.
    fn next_event(&mut self) -> io::Result<TermEvent>;

    /// Render one frame.
    fn draw(&mut self, frame: &Frame) -> io::Result<()>;
}
