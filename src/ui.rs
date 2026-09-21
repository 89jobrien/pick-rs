//! The interactive selection state machine — cursor movement, query editing,
//! filtering, and scrolling. Depends only on the [`Terminal`] port, so it
//! has no knowledge of `crossterm` or any other backend.

use std::io;

use crate::matching::{filter_choices, Choice};
use crate::port::{Frame, Key, Line, TermEvent, Terminal};

pub enum Outcome {
    /// Index into the (already re-sorted) choice list.
    Selected(usize),
    /// The literal query text, submitted via Alt+Enter.
    Typed(String),
    Cancelled,
}

pub struct Options {
    pub query: String,
    pub sort: bool,
}

struct State {
    query: Vec<char>,
    cursor: usize,
    choices: Vec<Choice>,
    selection: usize,
    yscroll: usize,
    sort: bool,
    dofilter: bool,
    /// Number of choices with score > 0 (or all, if the query is empty).
    visible_count: usize,
    choices_lines: u16,
}

/// Restores the terminal on drop, so a panic unwinding through `event_loop`
/// still leaves raw mode / the alternate screen — not just a clean return.
struct AutoLeave<'a, T: Terminal>(&'a mut T);

impl<T: Terminal> Drop for AutoLeave<'_, T> {
    fn drop(&mut self) {
        let _ = self.0.leave();
    }
}

/// Runs the selection loop and restores the terminal before returning its outcome.
pub fn run<T: Terminal>(
    choices: Vec<Choice>,
    opts: Options,
    term: &mut T,
) -> io::Result<(Vec<Choice>, Outcome)> {
    term.enter()?;
    let result = {
        let guard = AutoLeave(&mut *term);
        event_loop(guard.0, choices, opts)
    };
    // The guard's Drop above already made a best-effort attempt (needed for
    // panic-safety, where there's no Result to propagate); call leave()
    // again on the normal path so a real failure here still surfaces to the
    // caller instead of being silently swallowed.
    term.leave()?;
    result
}

fn event_loop<T: Terminal>(
    term: &mut T,
    choices: Vec<Choice>,
    opts: Options,
) -> io::Result<(Vec<Choice>, Outcome)> {
    let (_, rows) = term.size()?;
    let mut st = State {
        query: opts.query.chars().collect(),
        cursor: 0,
        choices,
        selection: 0,
        yscroll: 0,
        sort: opts.sort,
        dofilter: true,
        visible_count: 0,
        choices_lines: rows.saturating_sub(1),
    };
    st.cursor = st.query.len();

    loop {
        if st.dofilter {
            let query = st.query.clone();
            filter_choices(&mut st.choices, &query, st.sort);
            st.dofilter = false;
            st.selection = 0;
            st.yscroll = 0;
        }
        st.visible_count = if st.query.is_empty() {
            st.choices.len()
        } else {
            st.choices.iter().take_while(|c| c.score > 0.0).count()
        };

        // A resize can shrink choices_lines out from under the current
        // scroll position; re-clamp so the selection stays on screen.
        if st.selection >= st.yscroll + st.choices_lines as usize {
            st.yscroll = st.selection + 1 - st.choices_lines as usize;
        }
        if st.selection < st.yscroll {
            st.yscroll = st.selection;
        }

        term.draw(&frame(&st))?;

        match term.next_event()? {
            TermEvent::Resize(_, rows) => {
                st.choices_lines = rows.saturating_sub(1);
            }
            TermEvent::Key(key) => {
                if let Some(outcome) = handle_key(&mut st, key) {
                    return Ok((st.choices, outcome));
                }
            }
        }
    }
}

fn frame(st: &State) -> Frame<'_> {
    let lines = (0..st.choices_lines as usize)
        .filter_map(|row| {
            let idx = st.yscroll + row;
            let choice = st.choices.get(idx).filter(|_| idx < st.visible_count)?;
            let match_range = match (choice.match_start, choice.match_end) {
                (Some(s), Some(e)) => Some((s, e)),
                _ => None,
            };
            Some(Line {
                chars: &choice.chars,
                standout: idx == st.selection,
                match_range,
            })
        })
        .collect();

    Frame {
        query: &st.query,
        query_cursor: st.cursor,
        lines,
    }
}

/// Returns `Some(outcome)` when the loop should end.
fn handle_key(st: &mut State, key: Key) -> Option<Outcome> {
    match key {
        Key::AltEnter => return Some(Outcome::Typed(st.query.iter().collect())),
        Key::Enter => {
            if st.visible_count > 0 {
                return Some(Outcome::Selected(st.selection));
            }
        }
        Key::CtrlC => return Some(Outcome::Cancelled),
        Key::CtrlZ => { /* suspend not supported */ }
        Key::Backspace => {
            if st.cursor > 0 {
                st.query.remove(st.cursor - 1);
                st.cursor -= 1;
                st.dofilter = true;
            }
        }
        Key::Delete => delete_forward(st),
        Key::CtrlU => {
            st.query.drain(0..st.cursor);
            st.cursor = 0;
            st.dofilter = true;
        }
        Key::CtrlK => {
            st.query.truncate(st.cursor);
            st.dofilter = true;
        }
        Key::CtrlL => { /* force redraw: nothing to do, next frame redraws */ }
        Key::CtrlO => {
            st.sort = !st.sort;
            st.dofilter = true;
        }
        Key::CtrlW => {
            let mut i = st.cursor;
            while i > 0 && !is_word(st.query[i - 1]) {
                i -= 1;
            }
            while i > 0 && is_word(st.query[i - 1]) {
                i -= 1;
            }
            st.query.drain(i..st.cursor);
            st.cursor = i;
            st.dofilter = true;
        }
        Key::CtrlA => st.cursor = 0,
        Key::CtrlE => st.cursor = st.query.len(),
        Key::Down => move_down(st),
        Key::Up => move_up(st),
        Key::Left => move_left(st),
        Key::Right => move_right(st),
        Key::PageDown => {
            let lines = st.choices_lines as usize;
            if st.selection + lines < st.visible_count {
                st.selection += lines;
                st.yscroll = st.selection;
            } else if st.visible_count > 0 {
                st.selection = st.visible_count - 1;
            }
        }
        Key::PageUp => {
            let lines = st.choices_lines as usize;
            if st.selection > lines {
                st.selection -= lines;
                st.yscroll = st.selection;
            } else {
                st.selection = 0;
                st.yscroll = 0;
            }
        }
        Key::End => {
            if st.visible_count > 0 {
                st.selection = st.visible_count - 1;
            }
        }
        Key::Home => {
            st.selection = 0;
            st.yscroll = 0;
        }
        Key::Char(c) => {
            st.query.insert(st.cursor, c);
            st.cursor += 1;
            st.dofilter = true;
        }
        Key::Unknown => {}
    }
    None
}

fn delete_forward(st: &mut State) {
    if st.cursor < st.query.len() {
        st.query.remove(st.cursor);
        st.dofilter = true;
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn move_down(st: &mut State) {
    if st.visible_count > 0 && st.selection < st.visible_count - 1 {
        st.selection += 1;
        let lines = st.choices_lines as usize;
        if st.selection - st.yscroll == lines {
            st.yscroll += 1;
        }
    }
}

fn move_up(st: &mut State) {
    if st.selection > 0 {
        st.selection -= 1;
        if st.yscroll > st.selection {
            st.yscroll -= 1;
        }
    }
}

fn move_left(st: &mut State) {
    if st.cursor > 0 {
        st.cursor -= 1;
    }
}

fn move_right(st: &mut State) {
    if st.cursor < st.query.len() {
        st.cursor += 1;
    }
}
