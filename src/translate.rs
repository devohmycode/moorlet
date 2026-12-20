//! Translates a text typed or copied, through MyMemory's free service (no account, a few thousand
//! characters a day per address). The text leaves the PC for `api.mymemory.translated.net`: the
//! panel says so. The source language is detected; the target is chosen in the panel.

use std::sync::Mutex;

use serde::Deserialize;

use crate::panel::{self, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "translate", glyph: '\u{F2B7}', name: "Traduction", rows, toggle, command };

/// The target languages offered: code and name.
const TARGETS: [(&str, &str); 6] = [("fr", "Français"), ("en", "Anglais"), ("de", "Allemand"), ("es", "Espagnol"), ("it", "Italien"), ("pt", "Portugais")];
const MAX_TEXT: usize = 500;

#[derive(Default)]
struct State {
    target: usize,
    source: String,
    running: bool,
    result: Option<Result<String, String>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(s.get_or_insert_with(|| State { target: 1, ..Default::default() }))
}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "responseData")]
    data: Data,
    #[serde(rename = "responseStatus")]
    status: serde_json::Value,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "translatedText")]
    text: String,
}

/// `text` translated into `target` (an ISO 639-1 code).
pub fn translate(text: &str, target: &str) -> Result<String, String> {
    let path = format!("/get?q={}&langpair=Autodetect%7C{target}", crate::secure::encode(text));
    let body = crate::http::get("api.mymemory.translated.net", &path).map_err(|e| e.message())?;
    let reply: Reply = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if reply.status.as_u64().unwrap_or(200) != 200 && reply.status.as_str().unwrap_or("200") != "200" {
        return Err(reply.data.text);
    }
    Ok(html_unescape(&reply.data.text))
}

/// The few entities the service may send back.
fn html_unescape(text: &str) -> String {
    text.replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn start(text: String) {
    let text: String = text.trim().chars().take(MAX_TEXT).collect();
    if text.is_empty() {
        return;
    }
    let target = with(|s| {
        s.source = text.clone();
        s.running = true;
        s.result = None;
        TARGETS[s.target].0
    });
    std::thread::spawn(move || {
        let result = translate(&text, target);
        with(|s| {
            if s.source == text {
                s.running = false;
                s.result = Some(result);
            }
        });
    });
}

const FIELD: usize = 0;
const COPY: usize = 1;
const CLIPBOARD: usize = 2;
/// Choose a target: this plus its index.
const TARGET: usize = 10;

fn rows(base: usize, _: usize) -> Vec<Row> {
    let (target, source, running, result) = with(|s| (s.target, s.source.clone(), s.running, s.result.clone()));
    panel::stays_open(base + FIELD);
    let mut rows = vec![Row::Input { id: base + FIELD, placeholder: "Texte à traduire, puis Entrée".to_string(), value: String::new() }];
    rows.push(Row::Action { id: base + CLIPBOARD, glyph: Some('\u{E77F}'), text: "Traduire le texte copié".to_string() });
    if !source.is_empty() {
        rows.push(Row::Section(tools::short(&source, 60)));
        match (running, result) {
            (true, _) => rows.push(Row::Note("Traduction…".to_string())),
            (_, Some(Ok(text))) => {
                for line in wrap(&text, 56).into_iter().take(8) {
                    rows.push(Row::Note(line));
                }
                rows.push(Row::Action { id: base + COPY, glyph: Some('\u{E8C8}'), text: "Copier la traduction".to_string() });
            }
            (_, Some(Err(e))) => rows.push(Row::Note(format!("Échec : {}", tools::short(&e, 60)))),
            _ => {}
        }
    }
    rows.push(Row::Separator);
    rows.push(Row::Section("Traduire en".to_string()));
    for (i, (_, name)) in TARGETS.iter().enumerate() {
        rows.push(Row::Toggle { id: base + TARGET + i, glyph: None, text: name.to_string(), on: i == target });
    }
    rows.push(Row::Note("Service en ligne MyMemory : le texte quitte le PC".to_string()));
    rows
}

/// `text` cut into lines of about `width` characters, at spaces.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + word.chars().count() + 1 > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn toggle(offset: usize) {
    match offset {
        FIELD => start(panel::typed()),
        CLIPBOARD => {
            if let Some(text) = crate::panel::clipboard_text() {
                start(text);
            }
        }
        COPY => {
            if let Some(Ok(text)) = with(|s| s.result.clone()) {
                tools::copy_text(&text);
            }
        }
        o if (TARGET..TARGET + TARGETS.len()).contains(&o) => {
            let source = with(|s| {
                s.target = o - TARGET;
                s.source.clone()
            });
            // The text shown, translated again into the new language.
            if !source.is_empty() {
                start(source);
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
    fn lines_wrap_at_spaces() {
        assert_eq!(wrap("un deux trois quatre", 9), vec!["un deux", "trois", "quatre"]);
        assert_eq!(html_unescape("l&#39;eau"), "l'eau");
    }

    #[test]
    #[ignore = "uses the network"]
    fn bonjour_is_hello() {
        assert_eq!(translate("Bonjour", "en").unwrap().to_lowercase().trim_end_matches(['!', '.']), "hello");
    }
}
