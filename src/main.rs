//! Command-line frontend that reads choices from stdin and writes the selection to stdout.

use std::env;
use std::io::{self, Read, Write};
use std::process::ExitCode;

use pick::adapters::crossterm::CrosstermTerminal;
use pick::matching::Choice;
use pick::ui::{self, Options, Outcome};

struct Config {
    descriptions: bool,
    output_description: bool,
    query: String,
    sort: bool,
    use_alternate_screen: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            descriptions: false,
            output_description: false,
            query: String::new(),
            sort: true,
            use_alternate_screen: true,
        }
    }
}

fn usage() -> ! {
    eprintln!("usage: pick [-dKoSXx] [-q query]");
    std::process::exit(1);
}

fn parse_args() -> Config {
    let mut cfg = Config::default();
    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            i += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            usage();
        }

        let flags: Vec<char> = arg[1..].chars().collect();
        let mut fi = 0;
        while fi < flags.len() {
            match flags[fi] {
                'd' => cfg.descriptions = true,
                'K' => {} // keypad handling is delegated to crossterm; flag accepted for compatibility
                'o' => cfg.output_description = true,
                'S' => cfg.sort = false,
                'x' => cfg.use_alternate_screen = true,
                'X' => cfg.use_alternate_screen = false,
                'q' => {
                    let rest: String = flags[fi + 1..].iter().collect();
                    if !rest.is_empty() {
                        cfg.query = rest;
                    } else {
                        i += 1;
                        if i >= args.len() {
                            usage();
                        }
                        cfg.query = args[i].clone();
                    }
                    fi = flags.len();
                    continue;
                }
                _ => usage(),
            }
            fi += 1;
        }
        i += 1;
    }

    if i < args.len() {
        usage();
    }

    // -o only has an effect if descriptions are actually read and shown.
    cfg.output_description = cfg.output_description && cfg.descriptions;
    cfg
}

fn read_choices(descriptions: bool) -> io::Result<Vec<Choice>> {
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf)?;

    let mut lines: Vec<&str> = buf.split('\n').collect();
    if buf.ends_with('\n') {
        lines.pop();
    } else if !lines.is_empty() {
        // An incomplete trailing line (no newline) is discarded, matching
        // pick's `get_choices`, which only records a choice once a '\n' is
        // found.
        lines.pop();
    }

    let ifs = env::var("IFS").unwrap_or_default();
    let ifs = if ifs.is_empty() { " ".to_string() } else { ifs };

    let mut choices = Vec::with_capacity(lines.len());
    for (order, line) in lines.into_iter().enumerate() {
        let (string, description) = if descriptions {
            split_description(line, &ifs)
        } else {
            (line.to_string(), String::new())
        };
        choices.push(Choice::new(string, description, order));
    }
    Ok(choices)
}

/// Split off the description at the *last* occurrence of any IFS character,
/// mirroring `eager_strpbrk` + the split in `get_choices`.
fn split_description(line: &str, ifs: &str) -> (String, String) {
    match line.rfind(|c| ifs.contains(c)) {
        Some(pos) => (line[..pos].to_string(), line[pos + 1..].to_string()),
        None => (line.to_string(), String::new()),
    }
}

/// Make sure the terminal is never left in raw mode / the alternate screen,
/// regardless of how the process exits: a panic hook restores it before the
/// default hook prints the panic message (otherwise the message would be
/// invisible, then erased when the alternate screen is left afterwards), and
/// a background signal handler does the same for SIGTERM/SIGHUP.
fn install_graceful_exit_handling() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        pick::adapters::crossterm::emergency_restore();
        default_hook(info);
    }));

    if let Err(e) = pick::adapters::crossterm::install_signal_handler() {
        eprintln!("pick: warning: failed to install signal handler: {e}");
    }
}

fn main() -> ExitCode {
    install_graceful_exit_handling();

    let cfg = parse_args();

    let choices = match read_choices(cfg.descriptions) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("pick: failed to read choices: {e}");
            return ExitCode::FAILURE;
        }
    };

    let opts = Options {
        query: cfg.query,
        sort: cfg.sort,
    };

    let mut term = match CrosstermTerminal::new(cfg.use_alternate_screen) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("pick: failed to open controlling terminal: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (choices, outcome) = match ui::run(choices, opts, &mut term) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("pick: {e}");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();

    match outcome {
        Outcome::Selected(idx) => {
            let choice = &choices[idx];
            let _ = writeln!(out, "{}", choice.string);
            if cfg.output_description {
                let _ = writeln!(out, "{}", choice.description);
            }
            ExitCode::SUCCESS
        }
        Outcome::Typed(text) => {
            let _ = writeln!(out, "{text}");
            ExitCode::SUCCESS
        }
        Outcome::Cancelled => ExitCode::FAILURE,
    }
}
