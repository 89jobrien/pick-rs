use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{read, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::style::{Attribute, Print, SetAttribute};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, size, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthChar;

use crate::matching::{filter_choices, skip_escseq, Choice};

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
    pub use_alternate_screen: bool,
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
    columns: u16,
    choices_lines: u16,
}

pub fn run(choices: Vec<Choice>, opts: Options) -> io::Result<(Vec<Choice>, Outcome)> {
    let use_alt = opts.use_alternate_screen;
    let mut stdout = io::stdout();

    enable_raw_mode()?;
    if use_alt {
        execute!(stdout, EnterAlternateScreen)?;
    }

    let result = event_loop(&mut stdout, choices, opts);

    execute!(stdout, MoveTo(0, 0), Clear(ClearType::All), Show)?;
    if use_alt {
        execute!(stdout, LeaveAlternateScreen)?;
    }
    disable_raw_mode()?;

    result
}

fn event_loop(
    out: &mut impl Write,
    choices: Vec<Choice>,
    opts: Options,
) -> io::Result<(Vec<Choice>, Outcome)> {
    let (columns, rows) = size()?;
    let mut st = State {
        query: opts.query.chars().collect(),
        cursor: 0,
        choices,
        selection: 0,
        yscroll: 0,
        sort: opts.sort,
        dofilter: true,
        visible_count: 0,
        columns,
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

        draw(out, &mut st)?;

        match read()? {
            Event::Resize(cols, rows) => {
                st.columns = cols;
                st.choices_lines = rows.saturating_sub(1);
            }
            Event::Key(key) => {
                if let Some(outcome) = handle_key(&mut st, key) {
                    return Ok((st.choices, outcome));
                }
            }
            _ => {}
        }
    }
}

/// Returns `Some(outcome)` when the loop should end.
fn handle_key(st: &mut State, key: KeyEvent) -> Option<Outcome> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    match key.code {
        KeyCode::Enter if alt => {
            return Some(Outcome::Typed(st.query.iter().collect()));
        }
        KeyCode::Enter => {
            if st.visible_count > 0 {
                return Some(Outcome::Selected(st.selection));
            }
        }
        KeyCode::Char('c') if ctrl => return Some(Outcome::Cancelled),
        KeyCode::Char('z') if ctrl => { /* suspend not supported */ }
        KeyCode::Backspace => {
            if st.cursor > 0 {
                st.query.remove(st.cursor - 1);
                st.cursor -= 1;
                st.dofilter = true;
            }
        }
        KeyCode::Delete => delete_forward(st),
        KeyCode::Char('d') if ctrl => delete_forward(st),
        KeyCode::Char('u') if ctrl => {
            st.query.drain(0..st.cursor);
            st.cursor = 0;
            st.dofilter = true;
        }
        KeyCode::Char('k') if ctrl => {
            st.query.truncate(st.cursor);
            st.dofilter = true;
        }
        KeyCode::Char('l') if ctrl => { /* force redraw: nothing to do, next frame redraws */ }
        KeyCode::Char('o') if ctrl => {
            st.sort = !st.sort;
            st.dofilter = true;
        }
        KeyCode::Char('w') if ctrl => {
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
        KeyCode::Char('a') if ctrl => st.cursor = 0,
        KeyCode::Char('e') if ctrl => st.cursor = st.query.len(),
        KeyCode::Char('n') if ctrl => move_down(st),
        KeyCode::Char('p') if ctrl => move_up(st),
        KeyCode::Char('f') if ctrl => move_right(st),
        KeyCode::Char('b') if ctrl => move_left(st),
        KeyCode::Down => move_down(st),
        KeyCode::Up => move_up(st),
        KeyCode::Left => move_left(st),
        KeyCode::Right => move_right(st),
        KeyCode::PageDown => {
            let lines = st.choices_lines as usize;
            if st.selection + lines < st.visible_count {
                st.selection += lines;
                st.yscroll = st.selection;
            } else if st.visible_count > 0 {
                st.selection = st.visible_count - 1;
            }
        }
        KeyCode::PageUp => {
            let lines = st.choices_lines as usize;
            if st.selection > lines {
                st.selection -= lines;
                st.yscroll = st.selection;
            } else {
                st.selection = 0;
                st.yscroll = 0;
            }
        }
        KeyCode::End => {
            if st.visible_count > 0 {
                st.selection = st.visible_count - 1;
            }
        }
        KeyCode::Home => {
            st.selection = 0;
            st.yscroll = 0;
        }
        KeyCode::Char(c) if !ctrl && !alt => {
            st.query.insert(st.cursor, c);
            st.cursor += 1;
            st.dofilter = true;
        }
        _ => {}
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

fn draw(out: &mut impl Write, st: &mut State) -> io::Result<()> {
    if st.selection >= st.yscroll + st.choices_lines as usize {
        st.yscroll = st.selection + 1 - st.choices_lines as usize;
    }
    if st.selection < st.yscroll {
        st.yscroll = st.selection;
    }

    queue!(out, Hide, MoveTo(0, 0))?;

    let xscroll = if st.cursor as u16 >= st.columns {
        (st.cursor + 1 - st.columns as usize).min(st.query.len())
    } else {
        0
    };
    print_line(out, &st.query[xscroll..], st.columns, false, None)?;

    let lines = st.choices_lines as usize;
    for row in 0..lines {
        queue!(out, MoveTo(0, row as u16 + 1))?;
        let idx = st.yscroll + row;
        if idx < st.visible_count {
            let choice = &st.choices[idx];
            let range = match (choice.match_start, choice.match_end) {
                (Some(s), Some(e)) => Some((s, e)),
                _ => None,
            };
            print_line(out, &choice.chars, st.columns, idx == st.selection, range)?;
        } else {
            queue!(out, Clear(ClearType::CurrentLine))?;
        }
    }

    let cursor_col = (st.cursor - xscroll).min(st.columns as usize) as u16;
    queue!(out, MoveTo(cursor_col, 0), Show)?;
    out.flush()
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
