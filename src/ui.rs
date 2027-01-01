//! Small helpers for readable formatting: colors, bars, units, sections.

use std::sync::atomic::{AtomicBool, Ordering};

static COLOR: AtomicBool = AtomicBool::new(false);

pub fn set_color(on: bool) {
    COLOR.store(on, Ordering::Relaxed);
}

fn paint(code: &str, s: &str) -> String {
    if COLOR.load(Ordering::Relaxed) {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

pub fn bold(s: &str) -> String { paint("1", s) }
pub fn dim(s: &str) -> String { paint("2", s) }
pub fn cyan(s: &str) -> String { paint("1;36", s) }
pub fn green(s: &str) -> String { paint("32", s) }
pub fn yellow(s: &str) -> String { paint("33", s) }
pub fn red(s: &str) -> String { paint("31", s) }

/// Color chosen by a percentage threshold (green / yellow / red).
pub fn by_pct(pct: f32, s: &str) -> String {
    if pct >= 90.0 { red(s) } else if pct >= 60.0 { yellow(s) } else { green(s) }
}

/// Progress bar like `██████░░░░  60%`.
pub fn bar(pct: f32, width: usize) -> String {
    let pct = pct.clamp(0.0, 100.0);
    let filled = ((pct / 100.0) * width as f32).round() as usize;
    let mut s = String::new();
    s.push_str(&"█".repeat(filled));
    s.push_str(&dim(&"░".repeat(width - filled)));
    format!("{} {}", by_pct(pct, &s), by_pct(pct, &format!("{pct:>3.0}%")))
}

pub fn bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

pub fn kib(k: u64) -> String { bytes(k * 1024) }

/// Formats a table: the first row is the header, columns are padded to the widest cell.
pub fn table(rows: &[Vec<String>], indent: &str) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut w = vec![0usize; cols];
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(visible_len(c));
        }
    }
    let mut s = String::new();
    for (ri, r) in rows.iter().enumerate() {
        s.push_str(indent);
        for (i, c) in r.iter().enumerate() {
            let pad = w[i].saturating_sub(visible_len(c));
            if ri == 0 {
                s.push_str(&bold(c));
            } else {
                s.push_str(c);
            }
            if i + 1 < r.len() {
                s.push_str(&" ".repeat(pad + 2));
            }
        }
        s.push('\n');
    }
    s
}

/// Length of a string without ANSI escape sequences.
pub fn visible_len(s: &str) -> usize {
    let mut n = 0;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            if c == 'm' {
                esc = false;
            }
        } else if c == '\x1b' {
            esc = true;
        } else {
            n += 1;
        }
    }
    n
}
