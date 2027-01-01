//! Małe helpery do czytelnego formatowania: kolory, paski, jednostki, sekcje.

use std::fmt::{Display, Write};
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

/// Kolor zależny od progu procentowego (zielony / żółty / czerwony).
pub fn by_pct(pct: f32, s: &str) -> String {
    if pct >= 90.0 { red(s) } else if pct >= 60.0 { yellow(s) } else { green(s) }
}

/// Pasek postępu `[██████░░░░] 60%`.
pub fn bar(pct: f32, width: usize) -> String {
    let pct = pct.clamp(0.0, 100.0);
    let filled = ((pct / 100.0) * width as f32).round() as usize;
    let mut s = String::new();
    s.push_str(&"█".repeat(filled));
    s.push_str(&dim(&"░".repeat(width - filled)));
    format!("{} {}", by_pct(pct, &s).replace("░", "░"), by_pct(pct, &format!("{pct:>3.0}%")))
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

/// Bufor wyjściowy z pomocnikami do sekcji i par klucz-wartość.
pub struct Out {
    pub buf: String,
    pub label_w: usize,
    /// Nagłówek podsekcji wypisywany dopiero, gdy pojawi się pod nim jakaś treść.
    pending: Option<String>,
}

impl Out {
    pub fn new() -> Self {
        Self { buf: String::with_capacity(16 * 1024), label_w: 26, pending: None }
    }

    fn flush(&mut self) {
        if let Some(h) = self.pending.take() {
            let _ = writeln!(self.buf, "  {}", bold(&h));
        }
    }

    /// Dokleja gotowy fragment (np. z innego `Out`), zachowując kolejność nagłówków.
    pub fn append(&mut self, other: &Out) {
        self.flush();
        self.buf.push_str(&other.buf);
    }

    pub fn section(&mut self, title: &str) {
        self.pending = None;
        let line = "─".repeat(72usize.saturating_sub(title.chars().count() + 4));
        let _ = writeln!(self.buf, "\n{} {} {}", dim("──"), cyan(title), dim(&line));
    }

    pub fn sub(&mut self, title: &str) {
        self.pending = Some(title.to_string());
    }

    pub fn kv(&mut self, label: &str, val: impl Display) {
        self.flush();
        let _ = writeln!(self.buf, "  {:<w$} {}", dim(&format!("{label}")), val, w = self.label_w + ansi_extra(label));
    }

    pub fn kv_opt<T: Display>(&mut self, label: &str, val: Option<T>) {
        if let Some(v) = val {
            self.kv(label, v);
        }
    }

    pub fn raw(&mut self, s: impl Display) {
        self.flush();
        let _ = writeln!(self.buf, "{s}");
    }

    pub fn blank(&mut self) {
        self.pending = None;
        self.buf.push('\n');
    }

    pub fn note(&mut self, s: &str) {
        self.flush();
        let _ = writeln!(self.buf, "  {}", dim(s));
    }
}

/// `dim()` dokłada znaki ANSI, które psują wyrównanie `{:<w$}` – dokładamy je do szerokości.
fn ansi_extra(label: &str) -> usize {
    dim(label).chars().count() - label.chars().count()
}

/// Formatuje tabelę: pierwsza linia to nagłówek, kolumny wyrównane do maksymalnej szerokości.
pub fn table(rows: &[Vec<String>], indent: &str) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut w = vec![0usize; cols];
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let mut s = String::new();
    for (ri, r) in rows.iter().enumerate() {
        s.push_str(indent);
        for (i, c) in r.iter().enumerate() {
            let pad = w[i].saturating_sub(c.chars().count());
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
