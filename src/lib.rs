//! `pick`'s domain and infrastructure layers, as a library: the fuzzy
//! matching engine, the interactive selection state machine, the `Terminal`
//! port, and its `crossterm` adapter. `src/main.rs` is a thin binary on top
//! that owns only CLI-specific concerns (argument parsing, reading choices
//! from stdin, and installing graceful-exit handling).

pub mod adapters;
pub mod matching;
pub mod port;
pub mod ui;
