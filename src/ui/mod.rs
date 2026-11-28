//! UI layer: inline ratatui selector drawn on stderr, plus a plain-text table used as
//! a fallback when stderr isn't a TTY.

pub mod fuzzy;
pub mod render;
pub mod rows;
pub mod tui;
