use std::collections::VecDeque;
use std::sync::{OnceLock, RwLock};
use tokio::sync::broadcast;

const MAX_LINES: usize = 500;

#[derive(Clone, Debug)]
pub enum ConsoleEvent {
    Line(String),
    Clear,
}

struct ConsoleHub {
    buffer: RwLock<VecDeque<String>>,
    tx: broadcast::Sender<ConsoleEvent>,
    usage_tx: broadcast::Sender<()>,
}

fn hub() -> &'static ConsoleHub {
    static HUB: OnceLock<ConsoleHub> = OnceLock::new();
    HUB.get_or_init(|| {
        let (tx, _) = broadcast::channel(512);
        let (usage_tx, _) = broadcast::channel(128);
        let mut buffer = VecDeque::with_capacity(MAX_LINES);
        let ts = chrono::Utc::now().format("%H:%M:%S");
        buffer.push_back(format!("[{ts}] [INFO] 9Router console stream initialized"));
        ConsoleHub {
            buffer: RwLock::new(buffer),
            tx,
            usage_tx,
        }
    })
}

pub fn push(line: impl Into<String>) {
    let raw = line.into();
    let formatted = if raw.starts_with('[') && raw.len() > 10 && raw.as_bytes()[9] == b']' {
        raw
    } else {
        format!("[{}] {raw}", chrono::Utc::now().format("%H:%M:%S"))
    };
    let h = hub();
    if let Ok(mut buf) = h.buffer.write() {
        buf.push_back(formatted.clone());
        while buf.len() > MAX_LINES {
            buf.pop_front();
        }
    }
    let _ = h.tx.send(ConsoleEvent::Line(formatted));
}

pub fn clear() {
    let h = hub();
    if let Ok(mut buf) = h.buffer.write() {
        buf.clear();
    }
    let _ = h.tx.send(ConsoleEvent::Clear);
}

pub fn snapshot() -> Vec<String> {
    hub()
        .buffer
        .read()
        .map(|buf| buf.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn subscribe() -> broadcast::Receiver<ConsoleEvent> {
    hub().tx.subscribe()
}

pub fn notify_usage() {
    let _ = hub().usage_tx.send(());
}

pub fn subscribe_usage() -> broadcast::Receiver<()> {
    hub().usage_tx.subscribe()
}
