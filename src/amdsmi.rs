//! Integration with `amd-smi` (AMD SMI). We call the CLI with `--json` and only show what it
//! actually returned (`N/A` fields are skipped - on many APUs almost everything is N/A).

use crate::model::Out;
use serde_json::Value;
use std::process::Command;

pub fn binary() -> Option<String> {
    if let Ok(b) = std::env::var("AMDSMI_BIN") {
        return Some(b);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("amd-smi"))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
}

fn run_json(bin: &str, sub: &str, bdf: &str) -> Option<Value> {
    let out = Command::new(bin)
        .args([sub, "--json", "-g", bdf])
        .env("NO_COLOR", "1")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // amd-smi may print warnings before the JSON document.
    let start = text.find(|c| c == '{' || c == '[')?;
    serde_json::from_str(&text[start..]).ok()
}

/// Extracts a single GPU's data from the response shapes amd-smi is known to use.
fn gpu_entry(v: Value) -> Option<Value> {
    let arr = match v {
        Value::Object(mut m) => match m.remove("gpu_data") {
            Some(Value::Array(a)) => a,
            Some(other) => vec![other],
            None => return Some(Value::Object(m)),
        },
        Value::Array(a) => a,
        _ => return None,
    };
    let mut first = arr.into_iter().next()?;
    if let Value::Object(m) = &mut first {
        m.remove("gpu");
    }
    Some(first)
}

fn is_na(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => matches!(s.trim(), "" | "N/A" | "n/a" | "NONE" | "None"),
        _ => false,
    }
}

fn humanize(k: &str) -> String {
    let s = k.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "yes".into() } else { "no".into() }),
        Value::Object(m) if m.contains_key("value") && m.len() <= 2 => {
            let val = scalar(&m["value"])?;
            match m.get("unit").and_then(|u| u.as_str()) {
                Some(u) if !u.is_empty() => Some(format!("{val} {u}")),
                _ => Some(val),
            }
        }
        _ => None,
    }
}

/// Flattens a JSON tree into (path, value) leaves, skipping N/A values.
fn flatten(v: &Value, path: &mut Vec<String>, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) if scalar(v).is_none() => {
            for (k, val) in m {
                path.push(humanize(k));
                flatten(val, path, out);
                path.pop();
            }
        }
        Value::Array(a) => {
            for (i, val) in a.iter().enumerate() {
                path.push(format!("[{i}]"));
                flatten(val, path, out);
                path.pop();
            }
        }
        _ => {
            if is_na(v) {
                return;
            }
            if let Some(s) = scalar(v) {
                if !is_na(&Value::String(s.clone())) {
                    out.push((path.join(" › "), s));
                }
            }
        }
    }
}

/// Emits one group per top-level key; returns whether anything was shown.
fn print_tree(o: &mut Out, prefix: &str, v: &Value) -> bool {
    let Value::Object(m) = v else { return false };
    let mut shown = false;
    let mut general: Vec<(String, String)> = Vec::new();
    for (k, val) in m {
        let mut leaves = Vec::new();
        flatten(val, &mut Vec::new(), &mut leaves);
        if leaves.is_empty() {
            continue;
        }
        shown = true;
        // A scalar at the top level has an empty remaining path: collect those under "General".
        if scalar(val).is_some() {
            general.push((humanize(k), leaves.remove(0).1));
            continue;
        }
        o.sub(&format!("{prefix}: {}", humanize(k)));
        for (path, value) in leaves {
            o.kv(if path.is_empty() { "value" } else { &path }, value);
        }
    }
    if !general.is_empty() {
        o.sub(&format!("{prefix}: General"));
        for (k, val) in general {
            o.kv(&k, val);
        }
    }
    shown
}

pub fn section(o: &mut Out, bdf: &str) {
    let Some(bin) = binary() else {
        o.note("amd-smi not found in PATH (nix shell nixpkgs#rocmPackages.amdsmi, or set AMDSMI_BIN)");
        return;
    };
    if let Ok(out) = Command::new(&bin).arg("version").env("NO_COLOR", "1").output() {
        let t = String::from_utf8_lossy(&out.stdout);
        if let Some(line) = t.lines().find(|l| l.contains("AMDSMI")) {
            // Keep only the tool and library versions; the rest (uname) is noise.
            let short: Vec<&str> = line.split('|').take(2).map(|s| s.trim()).collect();
            o.kv("Version", short.join("  |  "));
        }
    }
    let mut shown_any = false;
    for (sub, title) in [
        ("static", "Static"),
        ("metric", "Metrics"),
        ("firmware", "Firmware"),
        ("process", "Processes"),
    ] {
        let Some(v) = run_json(&bin, sub, bdf).and_then(gpu_entry) else {
            continue;
        };
        if print_tree(o, title, &v) {
            shown_any = true;
        } else {
            o.note(&format!("{title} (amd-smi {sub}): every field is N/A on this card"));
        }
    }
    if !shown_any {
        o.note("amd-smi returned no data for this card");
    }
}
