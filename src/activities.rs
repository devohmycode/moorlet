//! Long operations in one place: compressing, converting, sharing, searching, the speed test.
//! Each source registers its operation, reports its progress, and ends it; the Tools panel
//! shows them, with a way to cancel those that can stop, and the Tools item turns busy while
//! one runs. Nothing is kept on disk: the list lives as long as Moorlet.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where an operation stands.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// An operation as the panel shows it.
#[derive(Clone, Debug)]
pub struct Activity {
    pub id: u64,
    /// The tool it comes from, such as « Compression ».
    pub source: String,
    pub label: String,
    pub state: State,
    /// From 0 to 1, when the source can tell.
    pub progress: Option<f32>,
    /// A dim line: what it is doing now, or how it ended.
    pub detail: String,
    /// Whether it can be stopped.
    pub cancellable: bool,
}

struct Entry {
    activity: Activity,
    cancel: Arc<AtomicBool>,
    ended: Option<Instant>,
}

static LIST: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// How long an ended operation stays in the list.
const KEEP: Duration = Duration::from_secs(10 * 60);
/// At most this many operations are kept, the oldest ended ones going first.
const MAX: usize = 20;

/// A running operation, held by its source. Dropped while still running, it ends as failed.
pub struct Handle {
    id: u64,
    cancel: Arc<AtomicBool>,
}

/// Registers an operation of `source` called `label`. `cancellable`: the source checks
/// `Handle::cancelled` and stops.
pub fn start(source: &str, label: &str, cancellable: bool) -> Handle {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut list) = LIST.lock() {
        prune(&mut list);
        list.push(Entry {
            activity: Activity {
                id,
                source: source.to_string(),
                label: label.to_string(),
                state: State::Running,
                progress: None,
                detail: String::new(),
                cancellable,
            },
            cancel: cancel.clone(),
            ended: None,
        });
    }
    Handle { id, cancel }
}

impl Handle {
    /// The operation's progress, from 0 to 1, and what it is doing.
    pub fn progress(&self, fraction: Option<f32>, detail: &str) {
        self.update(|a| {
            a.progress = fraction.map(|f| f.clamp(0.0, 1.0));
            a.detail = detail.to_string();
        });
    }

    /// Whether the user asked it to stop.
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Ends it: done with `detail` (such as the file written), or failed with the reason.
    pub fn finish(self, result: Result<String, String>) {
        let cancelled = self.cancelled();
        self.end(match result {
            _ if cancelled => (State::Cancelled, "Annulée".to_string()),
            Ok(detail) => (State::Done, detail),
            Err(reason) => (State::Failed, reason),
        });
    }

    fn update(&self, change: impl FnOnce(&mut Activity)) {
        if let Ok(mut list) = LIST.lock()
            && let Some(e) = list.iter_mut().find(|e| e.activity.id == self.id)
        {
            change(&mut e.activity);
        }
    }

    fn end(&self, (state, detail): (State, String)) {
        if let Ok(mut list) = LIST.lock()
            && let Some(e) = list.iter_mut().find(|e| e.activity.id == self.id && e.activity.state == State::Running)
        {
            e.activity.state = state;
            e.activity.detail = detail;
            if state == State::Done {
                e.activity.progress = Some(1.0);
            }
            e.ended = Some(Instant::now());
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.end((State::Failed, "Interrompue".to_string()));
    }
}

/// Drops the operations ended long ago, then the oldest ended ones past `MAX`.
fn prune(list: &mut Vec<Entry>) {
    list.retain(|e| e.ended.is_none_or(|t| t.elapsed() < KEEP));
    while list.len() >= MAX {
        match list.iter().position(|e| e.ended.is_some()) {
            Some(i) => {
                list.remove(i);
            }
            None => break,
        }
    }
}

/// Every operation, the newest first, with the speed test when it runs.
pub fn list() -> Vec<Activity> {
    let mut all: Vec<Activity> = LIST
        .lock()
        .map(|mut l| {
            prune(&mut l);
            l.iter().rev().map(|e| e.activity.clone()).collect()
        })
        .unwrap_or_default();
    if let crate::speedtest::State::Running { phase, progress, .. } = crate::speedtest::state() {
        all.insert(
            0,
            Activity { id: 0, source: "Réseau".into(), label: "Test de débit".into(), state: State::Running, progress: Some(progress), detail: phase, cancellable: false },
        );
    }
    all
}

/// Whether an operation runs now (the Tools item shows it).
pub fn busy() -> bool {
    list().iter().any(|a| a.state == State::Running)
}

/// Asks operation `id` to stop.
pub fn cancel(id: u64) {
    if let Ok(list) = LIST.lock()
        && let Some(e) = list.iter().find(|e| e.activity.id == id)
    {
        e.cancel.store(true, Ordering::Relaxed);
    }
}

/// Forgets the operations that have ended.
pub fn clear_ended() {
    if let Ok(mut list) = LIST.lock() {
        list.retain(|e| e.ended.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operation_runs_then_ends() {
        let h = start("Essai", "Une opération", true);
        let id = h.id;
        h.progress(Some(0.5), "à moitié");
        assert!(list().iter().any(|a| a.id == id && a.state == State::Running && a.progress == Some(0.5)));
        cancel(id);
        assert!(h.cancelled());
        h.finish(Ok("fini".into()));
        assert!(list().iter().any(|a| a.id == id && a.state == State::Cancelled));
    }

    #[test]
    fn a_dropped_handle_fails() {
        let h = start("Essai", "Abandonnée", false);
        let id = h.id;
        drop(h);
        assert!(list().iter().any(|a| a.id == id && a.state == State::Failed));
    }
}
