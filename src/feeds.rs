//! RSS and Atom feeds: up to 20, kept in `%APPDATA%\moorlet\feeds.json`. The address of a site
//! is enough: its page's declared feed is found. Only public HTTPS addresses are read, in UTF-8;
//! the articles live in memory and are read again when the panel opens after 15 minutes.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Data::Xml::Dom::{XmlDocument, XmlElement};
use windows::core::{HSTRING, Interface};

use crate::panel::{self, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "feeds", glyph: '\u{E789}', name: "Flux RSS", rows, toggle, command };

const FILE: &str = "feeds.json";
const MAX: usize = 20;
/// Articles shown per feed.
const PER_FEED: usize = 5;
const STALE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Feed {
    pub url: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    feeds: Vec<Feed>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Article {
    pub title: String,
    pub link: String,
    pub date: Option<u64>,
}

/// A feed read: its address, its articles or why not, and when.
type Reading = (String, Result<Vec<Article>, String>, Instant);

/// What was read, by feed.
static READ: Mutex<Vec<Reading>> = Mutex::new(Vec::new());
static BUSY: Mutex<bool> = Mutex::new(false);
static SAID: Mutex<String> = Mutex::new(String::new());

fn say(text: &str) {
    if let Ok(mut s) = SAID.lock() {
        *s = text.to_string();
    }
}

/// The text of `name`'s first child element of `e`, if any.
fn child_text(e: &XmlElement, name: &str) -> Option<String> {
    let list = e.GetElementsByTagName(&HSTRING::from(name)).ok()?;
    let node = list.Item(0).ok()?;
    Some(node.InnerText().ok()?.to_string_lossy().trim().to_string())
}

/// Atom's `<link href>` (the « alternate » one, else the first).
fn atom_link(e: &XmlElement) -> Option<String> {
    let list = e.GetElementsByTagName(&HSTRING::from("link")).ok()?;
    let mut first = None;
    for i in 0..list.Length().ok()? {
        let link: XmlElement = list.Item(i).ok()?.cast().ok()?;
        let href = link.GetAttribute(&HSTRING::from("href")).ok()?.to_string_lossy();
        let rel = link.GetAttribute(&HSTRING::from("rel")).ok()?.to_string_lossy();
        if rel.is_empty() || rel == "alternate" {
            return Some(href);
        }
        first.get_or_insert(href);
    }
    first
}

/// « Wed, 18 Dec 2026 10:00:00 +0100 » (RSS) in Unix milliseconds.
pub fn rfc822(text: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let words: Vec<&str> = text.split_whitespace().collect();
    let words = if words.first()?.ends_with(',') { &words[1..] } else { &words[..] };
    let day: u32 = words.first()?.parse().ok()?;
    let month = MONTHS.iter().position(|m| words.get(1).is_some_and(|w| w.to_lowercase().starts_with(m)))? as u32 + 1;
    let year: i32 = words.get(2)?.parse().ok()?;
    let mut clock = words.get(3)?.split(':');
    let (h, mi, s): (i64, i64, i64) = (clock.next()?.parse().ok()?, clock.next()?.parse().ok()?, clock.next().unwrap_or("0").parse().ok()?);
    let offset = match words.get(4).copied().unwrap_or("GMT") {
        z if z.starts_with('+') || z.starts_with('-') => {
            let n: i64 = z[1..].parse().ok()?;
            let minutes = n / 100 * 60 + n % 100;
            if z.starts_with('-') { -minutes } else { minutes }
        }
        _ => 0,
    };
    let secs = crate::dates::days_from_civil(year, month, day) * 86_400 + h * 3600 + mi * 60 + s - offset * 60;
    (secs >= 0).then_some(secs as u64 * 1000)
}

/// A feed's title and articles from its XML.
pub fn parse(xml: &str) -> Result<(String, Vec<Article>), String> {
    let doc = XmlDocument::new().map_err(|e| e.message())?;
    doc.LoadXml(&HSTRING::from(xml)).map_err(|_| "Flux illisible (XML)".to_string())?;
    let root = doc.DocumentElement().map_err(|e| e.message())?;
    let name = root.TagName().map_err(|e| e.message())?.to_string_lossy();
    let atom = name == "feed";
    let (item_tag, date_tags): (&str, &[&str]) = if atom { ("entry", &["updated", "published"]) } else { ("item", &["pubDate", "dc:date"]) };
    let title = if atom {
        child_text(&root, "title")
    } else {
        root.GetElementsByTagName(&HSTRING::from("channel")).ok().and_then(|l| l.Item(0).ok()).and_then(|n| n.cast::<XmlElement>().ok()).and_then(|c| child_text(&c, "title"))
    }
    .unwrap_or_default();
    let items = root.GetElementsByTagName(&HSTRING::from(item_tag)).map_err(|e| e.message())?;
    let mut articles = Vec::new();
    for i in 0..items.Length().unwrap_or(0).min(50) {
        let Ok(e) = items.Item(i).and_then(|n| n.cast::<XmlElement>()) else { continue };
        let link = if atom { atom_link(&e) } else { child_text(&e, "link") }.unwrap_or_default();
        let date = date_tags.iter().find_map(|t| child_text(&e, t)).and_then(|d| rfc822(&d).or_else(|| crate::oauth::parse_time(&d)));
        articles.push(Article { title: child_text(&e, "title").unwrap_or_default(), link, date });
    }
    if !atom && name != "rss" && name != "rdf:RDF" {
        return Err("Ce n'est pas un flux RSS ou Atom".to_string());
    }
    Ok((title, articles))
}

/// The feed a web page declares (`<link rel="alternate" type="application/rss+xml" href>`),
/// made absolute against `page`.
pub fn discover(html: &str, page: &str) -> Option<String> {
    let lower = html.to_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<link") {
        let start = at + i;
        let end = start + lower[start..].find('>')?;
        let tag = &lower[start..end];
        if tag.contains("application/rss+xml") || tag.contains("application/atom+xml") {
            let original = &html[start..end];
            let h = tag.find("href=")? + 5;
            let quote = original[h..].chars().next()?;
            let href: String = if quote == '"' || quote == '\'' { original[h + 1..].split(quote).next()?.to_string() } else { original[h..].split([' ', '/']).next()?.to_string() };
            return Some(absolute(&href.replace("&amp;", "&"), page));
        }
        at = end;
    }
    None
}

fn absolute(href: &str, page: &str) -> String {
    if href.starts_with("https://") || href.starts_with("http://") {
        return href.to_string();
    }
    let (host, _) = crate::secure::split_https(page).unwrap_or_default();
    if let Some(rest) = href.strip_prefix("//") {
        return format!("https://{rest}");
    }
    if href.starts_with('/') {
        return format!("https://{host}{href}");
    }
    let base = page.rsplit_once('/').map(|(b, _)| b).unwrap_or(page);
    format!("{base}/{href}")
}

/// Fetches `url` (HTTPS only) as text.
fn fetch(url: &str) -> Result<String, String> {
    let (host, path) = crate::secure::split_https(url).ok_or_else(|| "Adresse HTTPS publique seulement".to_string())?;
    if host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok() {
        return Err("Adresse HTTPS publique seulement".to_string());
    }
    crate::http::get(&host, &path).map_err(|e| e.message())
}

/// Reads `url`: a feed, or a page declaring one. The feed's own address, title and articles.
pub fn read(url: &str) -> Result<(String, String, Vec<Article>), String> {
    let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
    let body = fetch(&url)?;
    let head = body.trim_start().get(..400).unwrap_or(body.trim_start()).to_lowercase();
    if head.contains("<rss") || head.contains("<feed") || head.contains("<rdf") {
        let (title, articles) = parse(&body)?;
        return Ok((url, title, articles));
    }
    let feed = discover(&body, &url).ok_or_else(|| "Aucun flux déclaré sur cette page".to_string())?;
    let (title, articles) = parse(&fetch(&feed)?)?;
    Ok((feed, title, articles))
}

fn feeds() -> Vec<Feed> {
    tools::load::<Store>(FILE).feeds
}

/// Reads the feeds not read for 15 minutes (or all, `force`), in the background.
fn refresh(force: bool) {
    let stale = |f: &Feed| !READ.lock().is_ok_and(|r| r.iter().any(|(u, _, at)| *u == f.url && at.elapsed() < STALE));
    if !force && !feeds().iter().any(stale) {
        return;
    }
    if let Ok(mut busy) = BUSY.lock() {
        if *busy {
            return;
        }
        *busy = true;
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
        }
        for f in feeds() {
            let fresh = READ.lock().is_ok_and(|r| r.iter().any(|(u, _, at)| *u == f.url && at.elapsed() < STALE));
            if fresh && !force {
                continue;
            }
            let result = read(&f.url).map(|(_, _, a)| a);
            if let Ok(mut r) = READ.lock() {
                r.retain(|(u, _, _)| *u != f.url);
                r.push((f.url.clone(), result, Instant::now()));
            }
        }
        if let Ok(mut busy) = BUSY.lock() {
            *busy = false;
        }
    });
}

const FIELD: usize = 0;
const REFRESH: usize = 1;
/// Open an article: this plus feed × 10 + article.
const OPEN: usize = 100;
/// Remove a feed: this plus its index.
const REMOVE: usize = 400;
const PAGE_MANAGE: usize = 1;

fn article_at(offset: usize) -> Option<Article> {
    let f = feeds().get((offset - OPEN) / 10)?.clone();
    let r = READ.lock().ok()?;
    let (_, Ok(articles), _) = r.iter().find(|(u, _, _)| *u == f.url)? else { return None };
    articles.get((offset - OPEN) % 10).cloned()
}

fn rows(base: usize, sub: usize) -> Vec<Row> {
    let list = feeds();
    let mut rows = Vec::new();
    if sub == PAGE_MANAGE {
        panel::stays_open(base + FIELD);
        rows.push(Row::Input { id: base + FIELD, placeholder: "Adresse d'un site ou d'un flux, puis Entrée".to_string(), value: String::new() });
        let said = SAID.lock().map(|s| s.clone()).unwrap_or_default();
        if !said.is_empty() {
            rows.push(Row::Note(said));
        }
        for (i, f) in list.iter().enumerate() {
            panel::dismissible(rows.len(), base + REMOVE + i);
            rows.push(Row::Message { id: 0, title: tools::short(&f.title, 40), body: tools::short(&f.url, 50), time: String::new() });
        }
        rows.push(Row::Note("HTTPS seulement · 20 flux au plus".to_string()));
        return rows;
    }
    refresh(false);
    if list.is_empty() {
        rows.push(Row::Note("Aucun flux : ajoutez l'adresse d'un site".to_string()));
    }
    let read = READ.lock().map(|r| r.clone()).unwrap_or_default();
    for (k, f) in list.iter().enumerate() {
        rows.push(Row::Section(tools::short(&f.title, 40)));
        match read.iter().find(|(u, _, _)| *u == f.url) {
            None => rows.push(Row::Note("Lecture…".to_string())),
            Some((_, Err(e), _)) => rows.push(Row::Note(format!("Illisible : {}", tools::short(e, 50)))),
            Some((_, Ok(articles), _)) => {
                for (i, a) in articles.iter().take(PER_FEED).enumerate() {
                    let time = a.date.map(crate::dates::short).unwrap_or_default();
                    rows.push(Row::Message { id: base + OPEN + k * 10 + i, title: tools::short(&a.title, 60), body: String::new(), time });
                }
            }
        }
    }
    rows.push(Row::Separator);
    rows.push(Row::Page { page: tools::sub_page(base, PAGE_MANAGE), glyph: Some('\u{E710}'), text: "Ajouter ou retirer des flux".to_string() });
    rows.push(Row::Action { id: base + REFRESH, glyph: Some('\u{E72C}'), text: "Relire les flux".to_string() });
    rows
}

fn toggle(offset: usize) {
    match offset {
        FIELD => {
            let url = panel::typed().trim().to_string();
            if url.is_empty() {
                return;
            }
            let mut store: Store = tools::load(FILE);
            if store.feeds.len() >= MAX {
                return say("20 flux au plus");
            }
            say("Lecture du flux…");
            std::thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
                }
                match read(&url) {
                    Ok((feed, title, articles)) => {
                        if store.feeds.iter().any(|f| f.url == feed) {
                            return say("Ce flux est déjà suivi");
                        }
                        let title = if title.is_empty() { feed.clone() } else { title };
                        say(&format!("« {title} » ajouté"));
                        store.feeds.push(Feed { url: feed.clone(), title });
                        tools::save(FILE, &store);
                        if let Ok(mut r) = READ.lock() {
                            r.push((feed, Ok(articles), Instant::now()));
                        }
                    }
                    Err(e) => say(&e),
                }
            });
        }
        REFRESH => refresh(true),
        o if (REMOVE..REMOVE + MAX).contains(&o) => {
            let mut store: Store = tools::load(FILE);
            if o - REMOVE < store.feeds.len() {
                store.feeds.remove(o - REMOVE);
                tools::save(FILE, &store);
            }
        }
        _ => {}
    }
}

fn command(_: HWND, offset: usize) {
    if (OPEN..OPEN + MAX * 10).contains(&offset)
        && let Some(a) = article_at(offset)
        && a.link.starts_with("https://")
    {
        crate::launch(&a.link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_discovery() {
        assert_eq!(rfc822("Thu, 01 Jan 1970 01:00:00 +0100"), Some(0));
        assert_eq!(rfc822("01 Jan 1970 00:00:10 GMT"), Some(10_000));
        let html = r#"<head><link rel="alternate" type="application/rss+xml" title="x" href="/feed.xml"></head>"#;
        assert_eq!(discover(html, "https://example.com/blog/"), Some("https://example.com/feed.xml".to_string()));
        assert_eq!(absolute("feed.xml", "https://example.com/blog/index.html"), "https://example.com/blog/feed.xml");
    }

    #[test]
    fn feeds_are_parsed() {
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
        }
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Blog</title><item><title>Un</title><link>https://example.com/1</link><pubDate>Thu, 01 Jan 1970 00:00:01 GMT</pubDate></item></channel></rss>"#;
        let (title, a) = parse(rss).unwrap();
        assert_eq!(title, "Blog");
        assert_eq!(a, vec![Article { title: "Un".into(), link: "https://example.com/1".into(), date: Some(1000) }]);
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>A</title><entry><title>E</title><link href="https://e.com/x"/><updated>1970-01-01T00:00:02Z</updated></entry></feed>"#;
        let (title, a) = parse(atom).unwrap();
        assert_eq!(title, "A");
        assert_eq!(a[0].link, "https://e.com/x");
        assert_eq!(a[0].date, Some(2000));
    }
}
