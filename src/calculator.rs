//! The calculator page of the Tools panel, on the launcher's own calculator (`calc`): the result
//! shows as one types, Enter keeps the line in the session's history and copies the result, and
//! a line of the history copies it again. On top of `calc`, a percentage at the end works as on a
//! pocket calculator: « 200 + 10 % » is 220, « 200 − 10 % » 180, « 200 × 10 % » 20, « 15 % » 0,15.

use std::sync::Mutex;

use crate::calc;
use crate::panel::{self, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "calculator", glyph: '\u{E8EF}', name: "Calculatrice", rows, toggle, command };

/// Lines kept in the history.
const KEPT: usize = 10;

/// The session's calculations: the line typed and its result, the newest first.
static HISTORY: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// A number written alone, with a comma or a point.
fn number(text: &str) -> Option<f64> {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    t.replace(',', ".").parse().ok()
}

/// A value alone or an expression: `calc` wants an operation, a lone number is read here.
fn value(text: &str) -> Option<f64> {
    calc::evaluate(text).or_else(|| number(text))
}

/// The value of `text`, with a percentage at its end read as a pocket calculator does.
pub fn evaluate(text: &str) -> Option<f64> {
    let text = text.trim();
    let Some(before) = text.strip_suffix('%') else { return calc::evaluate(text) };
    // The last operator outside parentheses splits the base from the percentage.
    let mut depth = 0i32;
    let mut split = None;
    for (i, c) in before.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '+' | '-' | '−' | '*' | '×' | '/' | '÷' if depth == 0 && !before[..i].trim().is_empty() => split = Some((i, c)),
            _ => {}
        }
    }
    let Some((at, op)) = split else { return number(before).map(|p| p / 100.0) };
    let base = value(&before[..at])?;
    let percent = value(&before[at + op.len_utf8()..])?;
    let part = base * percent / 100.0;
    let result = match op {
        '+' => base + part,
        '-' | '−' => base - part,
        '*' | '×' => part,
        _ if percent == 0.0 => return None,
        _ => base / (percent / 100.0),
    };
    result.is_finite().then_some(result)
}

const FIELD: usize = 0;
const CLEAR: usize = 1;
/// Copy a line of the history: this plus its index.
const COPY: usize = 10;

fn history() -> Vec<(String, String)> {
    HISTORY.lock().map(|h| h.clone()).unwrap_or_default()
}

fn rows(base: usize, _: usize) -> Vec<Row> {
    let typed = panel::typed();
    panel::stays_open(base + FIELD);
    panel::live(base + FIELD);
    let mut rows = vec![Row::Input { id: base + FIELD, placeholder: "200 + 10 %, (4 + 6) / 3…".to_string(), value: typed.clone() }];
    match evaluate(&typed) {
        Some(v) => rows.push(Row::Section(format!("= {}", calc::written(v)))),
        None if typed.trim().is_empty() => rows.push(Row::Note("+ − × ÷, parenthèses, pourcentages · Entrée copie le résultat".to_string())),
        None => rows.push(Row::Note("…".to_string())),
    }
    let past = history();
    if !past.is_empty() {
        rows.push(Row::Separator);
        rows.push(Row::Section("Historique · un clic copie le résultat".to_string()));
        for (i, (line, result)) in past.iter().enumerate() {
            rows.push(Row::Action { id: base + COPY + i, glyph: None, text: format!("{} = {result}", tools::short(line, 30)) });
        }
        rows.push(Row::Action { id: base + CLEAR, glyph: Some('\u{E74D}'), text: "Effacer l'historique".to_string() });
    }
    rows
}

fn toggle(offset: usize) {
    match offset {
        FIELD => {
            let line = panel::typed().trim().to_string();
            if let Some(v) = evaluate(&line) {
                let result = calc::written(v);
                tools::copy_text(&result);
                if let Ok(mut h) = HISTORY.lock() {
                    h.insert(0, (line, result));
                    h.truncate(KEPT);
                }
            }
        }
        CLEAR => {
            if let Ok(mut h) = HISTORY.lock() {
                h.clear();
            }
        }
        o if (COPY..COPY + KEPT).contains(&o) => {
            if let Some((_, result)) = history().get(o - COPY) {
                tools::copy_text(result);
            }
        }
        _ => {}
    }
}

fn command(_: HWND, _: usize) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_work_as_on_a_pocket_calculator() {
        assert_eq!(evaluate("200 + 10 %"), Some(220.0));
        assert_eq!(evaluate("200 - 10%"), Some(180.0));
        assert_eq!(evaluate("200 × 10 %"), Some(20.0));
        assert_eq!(evaluate("15 %"), Some(0.15));
        assert_eq!(evaluate("(100 + 100) + 10 %"), Some(220.0));
        assert_eq!(evaluate("2 + 3"), Some(5.0));
        assert_eq!(evaluate("abc"), None);
    }
}
