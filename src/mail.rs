//! Mail: Gmail's unread messages in the inbox, read with the `gmail.metadata` scope only — their
//! sender, subject and date, never their body. The count goes on the Tools item's badge. The
//! Google account is the one the clock's « Agendas en ligne » connects (see `oauth`).

use std::sync::Mutex;

use serde_json::Value;

use crate::oauth::{self, Provider};
use crate::panel::Row;
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "mail", glyph: '\u{E715}', name: "Courrier", rows, toggle, command };

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub id: String,
    pub from: String,
    pub subject: String,
    /// Unix milliseconds.
    pub date: u64,
}

#[derive(Default)]
struct Inbox {
    unread: u32,
    messages: Vec<Message>,
    error: Option<String>,
    read: bool,
}

static INBOX: Mutex<Option<Inbox>> = Mutex::new(None);

/// Unread messages in the inbox (0 when no account is connected).
pub fn unread() -> u32 {
    INBOX.lock().ok().and_then(|i| i.as_ref().map(|i| i.unread)).unwrap_or(0)
}

pub fn clear() {
    if let Ok(mut i) = INBOX.lock() {
        *i = None;
    }
}

/// « Jean Dupont <jean@…> » as « Jean Dupont ».
fn display_name(from: &str) -> String {
    let name = from.split('<').next().unwrap_or(from).trim().trim_matches('"').trim();
    if name.is_empty() { from.trim_matches(['<', '>', ' ']).to_string() } else { name.to_string() }
}

fn read() -> Result<(u32, Vec<Message>), String> {
    let g = Provider::Google;
    let host = "gmail.googleapis.com";
    let label = oauth::get(g, host, "/gmail/v1/users/me/labels/INBOX", &[])?;
    let unread = label.get("messagesUnread").and_then(Value::as_u64).unwrap_or(0) as u32;
    let list = oauth::get(g, host, "/gmail/v1/users/me/messages?labelIds=INBOX&labelIds=UNREAD&maxResults=10", &[])?;
    let mut messages = Vec::new();
    for m in list.get("messages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let Some(id) = m.get("id").and_then(Value::as_str) else { continue };
        let path = format!("/gmail/v1/users/me/messages/{id}?format=metadata&metadataHeaders=From&metadataHeaders=Subject");
        let Ok(full) = oauth::get(g, host, &path, &[]) else { continue };
        let header = |name: &str| -> String {
            full.get("payload")
                .and_then(|p| p.get("headers"))
                .and_then(Value::as_array)
                .and_then(|hs| hs.iter().find(|h| h.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name))))
                .and_then(|h| h.get("value"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let date = full.get("internalDate").and_then(Value::as_str).and_then(|d| d.parse().ok()).unwrap_or(0);
        messages.push(Message { id: id.to_string(), from: display_name(&header("From")), subject: header("Subject"), date });
    }
    Ok((unread, messages))
}

/// Reads the inbox again (from the accounts' background thread).
pub fn refresh() {
    let result = read();
    if let Ok(mut i) = INBOX.lock() {
        let inbox = i.get_or_insert_with(Inbox::default);
        inbox.read = true;
        match result {
            Ok((unread, messages)) => {
                inbox.unread = unread;
                inbox.messages = messages;
                inbox.error = None;
            }
            Err(e) => inbox.error = Some(e),
        }
    }
}

const REFRESH: usize = 0;
const OPEN_INBOX: usize = 1;
/// Open a message: this plus its index.
const OPEN: usize = 10;
/// The account's lines (see `oauth::provider_rows`).
const ACCOUNT: usize = 500;

fn messages() -> Vec<Message> {
    INBOX.lock().ok().and_then(|i| i.as_ref().map(|i| i.messages.clone())).unwrap_or_default()
}

fn rows(base: usize, _: usize) -> Vec<Row> {
    if !oauth::connected(Provider::Google) {
        let mut rows = vec![Row::Note("Connectez un compte Google pour lire les en-têtes des messages non lus".to_string())];
        rows.extend(oauth::provider_rows(Provider::Google, base + ACCOUNT));
        return rows;
    }
    let (unread, list, error, read) = INBOX
        .lock()
        .ok()
        .and_then(|i| i.as_ref().map(|i| (i.unread, i.messages.clone(), i.error.clone(), i.read)))
        .unwrap_or((0, Vec::new(), None, false));
    let mut rows = vec![Row::Section(match (read, unread) {
        (false, _) => "Lecture de la boîte…".to_string(),
        (_, 0) => "Aucun message non lu".to_string(),
        (_, 1) => "1 message non lu".to_string(),
        (_, n) => format!("{n} messages non lus"),
    })];
    for (i, m) in list.iter().enumerate() {
        let subject = if m.subject.is_empty() { "(sans objet)".to_string() } else { tools::short(&m.subject, 60) };
        rows.push(Row::Message { id: base + OPEN + i, title: tools::short(&m.from, 36), body: subject, time: crate::dates::short(m.date) });
    }
    if let Some(e) = error {
        rows.push(Row::Note(format!("Lecture impossible : {}", tools::short(&e, 50))));
    }
    rows.push(Row::Separator);
    rows.push(Row::Action { id: base + REFRESH, glyph: Some('\u{E72C}'), text: "Relire maintenant".to_string() });
    rows.push(Row::Command { id: base + OPEN_INBOX, glyph: Some('\u{E8A7}'), text: "Ouvrir Gmail".to_string(), detail: None });
    rows.push(Row::Note("En-têtes seulement, jamais le contenu".to_string()));
    rows
}

fn toggle(offset: usize) {
    match offset {
        REFRESH => {
            std::thread::spawn(refresh);
        }
        o if o >= ACCOUNT => oauth::toggle(o - ACCOUNT),
        _ => {}
    }
}

fn command(_: HWND, offset: usize) {
    match offset {
        OPEN_INBOX => crate::launch("https://mail.google.com/mail/u/0/#inbox"),
        o if (OPEN..OPEN + 10).contains(&o) => {
            if let Some(m) = messages().get(o - OPEN) {
                crate::launch(&format!("https://mail.google.com/mail/u/0/#inbox/{}", m.id));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders_show_their_name() {
        assert_eq!(display_name("\"Jean Dupont\" <jean@example.com>"), "Jean Dupont");
        assert_eq!(display_name("<jean@example.com>"), "jean@example.com");
    }
}
