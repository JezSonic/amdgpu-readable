//! Display-independent data model. The collectors build a [`Snapshot`]; the terminal renderer
//! (`text.rs`) and the GUI (`gui.rs`) both render it.

use std::fmt::Display;

/// Semantic color of a piece of text. Renderers map it to whatever fits them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Dim,
    Ok,
    Warn,
    Bad,
}

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Debug)]
pub enum Value {
    /// Plain or toned text, possibly made of several spans.
    Text(Vec<Span>),
    /// A gauge, `pct` in 0..=100, with optional extra text (e.g. "1600 MHz").
    Bar { pct: f32, text: Option<String> },
    /// A list of short values; the flag marks the highlighted (e.g. active) one.
    Chips(Vec<(String, bool)>),
}

impl Value {
    pub fn text(s: impl Into<String>) -> Self {
        Self::toned(s, Tone::Normal)
    }

    pub fn toned(s: impl Into<String>, tone: Tone) -> Self {
        Self::Text(vec![Span { text: s.into(), tone }])
    }

    pub fn spans(spans: Vec<(String, Tone)>) -> Self {
        Self::Text(spans.into_iter().map(|(text, tone)| Span { text, tone }).collect())
    }

    pub fn bar(pct: f32, text: Option<String>) -> Self {
        Self::Bar { pct: pct.clamp(0.0, 100.0), text }
    }

    pub fn chips<I: IntoIterator<Item = String>>(it: I) -> Self {
        Self::Chips(it.into_iter().map(|s| (s, false)).collect())
    }

    /// Plain-text form, used for searching and for copying.
    pub fn plain(&self) -> String {
        match self {
            Value::Text(spans) => spans.iter().map(|s| s.text.as_str()).collect(),
            Value::Bar { pct, text } => match text {
                Some(t) => format!("{pct:.0}%  {t}"),
                None => format!("{pct:.0}%"),
            },
            Value::Chips(c) => c.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>().join("  "),
        }
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::text(s)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::text(s)
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub value: Value,
}

#[derive(Clone, Debug)]
pub enum Block {
    Items { title: Option<String>, items: Vec<Item> },
    Table { title: Option<String>, header: Vec<String>, rows: Vec<Vec<Value>>, split: bool },
    /// Pre-formatted lines (shown in a monospace font).
    Lines { title: Option<String>, lines: Vec<(String, Tone)> },
    Note(String),
}

#[derive(Clone, Debug)]
pub struct Section {
    pub id: String,
    pub title: String,
    pub blocks: Vec<Block>,
}

/// A headline figure for the GUI dashboard.
#[derive(Clone, Debug)]
pub struct Tile {
    pub key: String,
    pub label: String,
    pub value: String,
    pub detail: String,
    pub pct: Option<f32>,
}

/// A live chart: which numeric series (keys of `Snapshot::series`) it plots.
#[derive(Clone, Debug)]
pub struct ChartSpec {
    pub id: String,
    pub title: String,
    pub unit: String,
    /// (series key, legend label)
    pub series: Vec<(String, String)>,
    /// Fixed upper bound of the Y axis (e.g. 100 for percentages).
    pub y_max: Option<f64>,
    pub open_by_default: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub title: String,
    pub subtitle: String,
    /// Seconds since the collector started.
    pub time: f64,
    pub sections: Vec<Section>,
    pub tiles: Vec<Tile>,
    /// Numeric samples for the history charts (key, value).
    pub series: Vec<(String, f64)>,
    pub charts: Vec<ChartSpec>,
}

/// Builder used by the collectors. Sub-section titles are lazy: a title without any content
/// after it is dropped.
#[derive(Default)]
pub struct Out {
    sections: Vec<Section>,
    pending_title: Option<String>,
    group: Option<(Option<String>, Vec<Item>)>,
}

impl Out {
    pub fn new() -> Self {
        Self::default()
    }

    fn finish_group(&mut self) {
        if let Some((title, items)) = self.group.take() {
            if !items.is_empty() {
                self.push_block(Block::Items { title, items });
            }
        }
    }

    fn push_block(&mut self, b: Block) {
        if let Some(s) = self.sections.last_mut() {
            s.blocks.push(b);
        }
    }

    pub fn section(&mut self, id: &str, title: &str) {
        self.finish_group();
        self.pending_title = None;
        self.sections.push(Section { id: id.into(), title: title.into(), blocks: Vec::new() });
    }

    /// Starts a new titled group; the title only appears once content follows.
    pub fn sub(&mut self, title: &str) {
        self.finish_group();
        self.pending_title = Some(title.to_string());
    }

    pub fn blank(&mut self) {
        self.finish_group();
        self.pending_title = None;
    }

    pub fn kv_v(&mut self, label: &str, value: Value) {
        if self.group.is_none() {
            self.group = Some((self.pending_title.take(), Vec::new()));
        }
        if let Some((_, items)) = &mut self.group {
            items.push(Item { label: label.to_string(), value });
        }
    }

    pub fn kv(&mut self, label: &str, val: impl Display) {
        self.kv_v(label, Value::text(val.to_string()));
    }

    pub fn kv_opt<T: Display>(&mut self, label: &str, val: Option<T>) {
        if let Some(v) = val {
            self.kv(label, v);
        }
    }

    pub fn toned(&mut self, label: &str, val: impl Display, tone: Tone) {
        self.kv_v(label, Value::toned(val.to_string(), tone));
    }

    pub fn bar(&mut self, label: &str, pct: f32, text: Option<String>) {
        self.kv_v(label, Value::bar(pct, text));
    }

    pub fn chips(&mut self, label: &str, chips: Vec<(String, bool)>) {
        self.kv_v(label, Value::Chips(chips));
    }

    pub fn table(&mut self, header: &[&str], rows: Vec<Vec<Value>>) {
        self.table_ext(header, rows, false);
    }

    /// `split` lets the terminal renderer print a long table as two side-by-side halves.
    pub fn table_ext(&mut self, header: &[&str], rows: Vec<Vec<Value>>, split: bool) {
        self.finish_group();
        let title = self.pending_title.take();
        self.push_block(Block::Table { title, header: header.iter().map(|s| s.to_string()).collect(), rows, split });
    }

    pub fn lines(&mut self, lines: Vec<(String, Tone)>) {
        self.finish_group();
        let title = self.pending_title.take();
        self.push_block(Block::Lines { title, lines });
    }

    pub fn note(&mut self, s: &str) {
        self.finish_group();
        self.pending_title = None;
        self.push_block(Block::Note(s.to_string()));
    }

    pub fn into_sections(mut self) -> Vec<Section> {
        self.finish_group();
        self.sections
    }
}
