//! Terminal renderer: turns a [`Snapshot`] into colored text.

use crate::model::{Block, Section, Snapshot, Tone, Value};
use crate::ui;
use std::fmt::Write;

fn paint(s: &str, tone: Tone) -> String {
    match tone {
        Tone::Normal => s.to_string(),
        Tone::Dim => ui::dim(s),
        Tone::Ok => ui::green(s),
        Tone::Warn => ui::yellow(s),
        Tone::Bad => ui::red(s),
    }
}

fn value(v: &Value, bar_w: usize) -> String {
    match v {
        Value::Text(spans) => spans.iter().map(|s| paint(&s.text, s.tone)).collect(),
        Value::Bar { pct, text } => {
            let b = ui::bar(*pct, bar_w);
            match text {
                Some(t) => format!("{b}  {}", ui::dim(t)),
                None => b,
            }
        }
        Value::Chips(c) => c
            .iter()
            .map(|(s, hi)| if *hi { ui::green(&format!("[{s}]")) } else { s.clone() })
            .collect::<Vec<_>>()
            .join("  "),
    }
}

const LABEL_W: usize = 28;

fn section_header(out: &mut String, title: &str) {
    let line = "─".repeat(72usize.saturating_sub(title.chars().count() + 4));
    let _ = writeln!(out, "\n{} {} {}", ui::dim("──"), ui::cyan(title), ui::dim(&line));
}

fn table(out: &mut String, header: &[String], rows: &[Vec<Value>], split: bool, indent: &str) {
    let mut cells: Vec<Vec<String>> = vec![header.to_vec()];
    cells.extend(rows.iter().map(|r| r.iter().map(|v| value(v, 12)).collect()));
    if !split || cells.len() < 6 {
        out.push_str(&ui::table(&cells, indent));
        return;
    }
    // Two halves side by side (long, narrow tables such as IP discovery).
    let half = cells.len().div_ceil(2);
    let left = ui::table(&cells[..half], indent);
    let right_rows: Vec<Vec<String>> = std::iter::once(cells[0].clone()).chain(cells[half..].iter().cloned()).collect();
    let right = ui::table(&right_rows, "");
    let (l, r): (Vec<_>, Vec<_>) = (left.lines().collect(), right.lines().collect());
    let lw = l.iter().map(|x| ui::visible_len(x)).max().unwrap_or(0);
    for (i, line) in l.iter().enumerate() {
        match r.get(i) {
            Some(rl) => {
                let pad = " ".repeat(lw.saturating_sub(ui::visible_len(line)) + 4);
                let _ = writeln!(out, "{line}{pad}{rl}");
            }
            None => {
                let _ = writeln!(out, "{line}");
            }
        }
    }
}

pub fn render_section(out: &mut String, s: &Section) {
    section_header(out, &s.title);
    for (i, b) in s.blocks.iter().enumerate() {
        let title = match b {
            Block::Items { title, .. } | Block::Table { title, .. } | Block::Lines { title, .. } => title.as_ref(),
            Block::Note(_) => None,
        };
        if let Some(t) = title {
            if i > 0 {
                out.push('\n');
            }
            let _ = writeln!(out, "  {}", ui::bold(t));
        }
        match b {
            Block::Items { items, .. } => {
                for it in items {
                    let pad = LABEL_W.saturating_sub(it.label.chars().count());
                    let _ = writeln!(out, "  {}{} {}", ui::dim(&it.label), " ".repeat(pad), value(&it.value, 24));
                }
            }
            Block::Table { header, rows, split, .. } => table(out, header, rows, *split, "    "),
            Block::Lines { lines, .. } => {
                for (l, tone) in lines {
                    let _ = writeln!(out, "    {}", paint(l, *tone));
                }
            }
            Block::Note(n) => {
                let _ = writeln!(out, "  {}", ui::dim(n));
            }
        }
    }
}

pub fn render(snap: &Snapshot) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}{}{}",
        ui::bold("▌"),
        ui::cyan(&format!(" {} ", snap.title)),
        ui::dim(&format!("  {}", snap.subtitle))
    );
    for s in &snap.sections {
        render_section(&mut out, s);
    }
    out
}

/// Plain-text rendering without any colors (for copying from the GUI).
pub fn render_plain(snap: &Snapshot) -> String {
    ui::set_color(false);
    render(snap)
}
