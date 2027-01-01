//! Integracja z `amd-smi` (AMD SMI). Wywołujemy CLI z `--json` i pokazujemy tylko to,
//! co faktycznie zwróciło (pola `N/A` są pomijane – na wielu APU prawie wszystko jest N/A).

use crate::ui::{self, Out};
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
    // amd-smi potrafi wypisać ostrzeżenia przed JSON-em.
    let start = text.find(|c| c == '{' || c == '[')?;
    serde_json::from_str(&text[start..]).ok()
}

/// Wyciąga dane jednego GPU z typowych kształtów odpowiedzi amd-smi.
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
        Value::Bool(b) => Some(if *b { "tak".into() } else { "nie".into() }),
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

/// Rekurencyjnie drukuje drzewo, zwracając, ile linii faktycznie wypisano.
fn print_tree(o: &mut Out, v: &Value, depth: usize) -> usize {
    let pad = "  ".repeat(depth);
    let mut count = 0;
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                if is_na(val) {
                    continue;
                }
                if let Some(s) = scalar(val) {
                    if is_na(&Value::String(s.clone())) {
                        continue;
                    }
                    o.raw(format!("  {pad}{:<28} {s}", ui::dim(&humanize(k))));
                    count += 1;
                } else {
                    // Najpierw sprawdź, czy poddrzewo w ogóle coś ma.
                    let mut probe = Out::new();
                    if print_tree(&mut probe, val, depth + 1) > 0 {
                        o.raw(format!("  {pad}{}", ui::bold(&humanize(k))));
                        o.buf.push_str(&probe.buf);
                        count += 1 + probe.buf.lines().count();
                    }
                }
            }
        }
        Value::Array(a) => {
            for (i, val) in a.iter().enumerate() {
                if is_na(val) {
                    continue;
                }
                if let Some(s) = scalar(val) {
                    o.raw(format!("  {pad}{:<28} {s}", ui::dim(&format!("[{i}]"))));
                    count += 1;
                } else {
                    let mut probe = Out::new();
                    if print_tree(&mut probe, val, depth + 1) > 0 {
                        o.raw(format!("  {pad}{}", ui::bold(&format!("[{i}]"))));
                        o.buf.push_str(&probe.buf);
                        count += 1 + probe.buf.lines().count();
                    }
                }
            }
        }
        _ => {}
    }
    count
}

pub fn section(o: &mut Out, bdf: &str) {
    let Some(bin) = binary() else {
        o.note("amd-smi nie znaleziono w PATH (nix shell nixpkgs#rocmPackages.amdsmi, albo ustaw AMDSMI_BIN)");
        return;
    };
    if let Ok(out) = Command::new(&bin).arg("version").env("NO_COLOR", "1").output() {
        let t = String::from_utf8_lossy(&out.stdout);
        if let Some(line) = t.lines().find(|l| l.contains("AMDSMI")) {
            // Bierzemy tylko wersję narzędzia i biblioteki, reszta (uname) jest szumem.
            let short: Vec<&str> = line.split('|').take(2).map(|s| s.trim()).collect();
            o.kv("Wersja", short.join("  |  "));
        }
    }
    let mut shown_any = false;
    for (sub, title) in [
        ("static", "Statyczne (amd-smi static)"),
        ("metric", "Metryki (amd-smi metric)"),
        ("firmware", "Firmware (amd-smi firmware)"),
        ("process", "Procesy (amd-smi process)"),
    ] {
        let Some(v) = run_json(&bin, sub, bdf).and_then(gpu_entry) else {
            continue;
        };
        let mut sec = Out::new();
        if print_tree(&mut sec, &v, 0) > 0 {
            o.sub(title);
            o.append(&sec);
            shown_any = true;
        } else {
            o.note(&format!("{title}: wszystkie pola N/A na tej karcie"));
        }
    }
    if !shown_any {
        o.note("amd-smi nie zwrócił żadnych danych dla tej karty");
    }
}
