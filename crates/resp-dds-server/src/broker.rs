//! Pub/Sub-Broker: bildet ioBrokers Notify-Fluss ab
//! (`PUBLISH io.<id>` -> alle `PSUBSCRIBE io.<pattern>`-Abonnenten).
//!
//! In-Memory fuer Phase 0; im DDS-Backend wird `publish` ein Topic-Write und
//! `psubscribe` ein ContentFilteredTopic-Reader. Die Push-Frames sind bereits
//! RESP-korrekt (`message`/`pmessage`), damit Clients unveraendert funktionieren.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use tokio::sync::mpsc;

use crate::resp::RespValue;
use crate::store::glob_match;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_conn_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

struct Subscriber {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    channels: Vec<Vec<u8>>,
    patterns: Vec<Vec<u8>>,
}

#[derive(Default)]
pub struct Broker {
    subs: Mutex<HashMap<u64, Subscriber>>,
}

impl Broker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registriert eine Verbindung und liefert den Empfaenger fuer Push-Frames.
    pub fn register(&self, id: u64) -> mpsc::UnboundedReceiver<Vec<u8>> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.subs.lock().unwrap().insert(
            id,
            Subscriber {
                tx,
                channels: Vec::new(),
                patterns: Vec::new(),
            },
        );
        rx
    }

    pub fn remove(&self, id: u64) {
        self.subs.lock().unwrap().remove(&id);
    }

    pub fn subscribe(&self, id: u64, channel: &[u8]) {
        if let Some(s) = self.subs.lock().unwrap().get_mut(&id) {
            if !s.channels.iter().any(|c| c == channel) {
                s.channels.push(channel.to_vec());
            }
        }
    }

    pub fn psubscribe(&self, id: u64, pattern: &[u8]) {
        if let Some(s) = self.subs.lock().unwrap().get_mut(&id) {
            if !s.patterns.iter().any(|p| p == pattern) {
                s.patterns.push(pattern.to_vec());
            }
        }
    }

    pub fn unsubscribe(&self, id: u64, channel: &[u8]) {
        if let Some(s) = self.subs.lock().unwrap().get_mut(&id) {
            s.channels.retain(|c| c != channel);
        }
    }

    pub fn punsubscribe(&self, id: u64, pattern: &[u8]) {
        if let Some(s) = self.subs.lock().unwrap().get_mut(&id) {
            s.patterns.retain(|p| p != pattern);
        }
    }

    /// Verteilt `payload` auf `channel`. Liefert die Anzahl belieferter Abonnenten
    /// (exakte + Pattern-Treffer, wie Redis es zaehlt).
    pub fn publish(&self, channel: &[u8], payload: &[u8]) -> i64 {
        let subs = self.subs.lock().unwrap();
        let mut count = 0i64;
        for s in subs.values() {
            for c in &s.channels {
                if c == channel {
                    let frame = RespValue::Array(vec![
                        RespValue::bulk("message"),
                        RespValue::Bulk(channel.to_vec()),
                        RespValue::Bulk(payload.to_vec()),
                    ]);
                    if s.tx.send(frame.encode()).is_ok() {
                        count += 1;
                    }
                }
            }
            for p in &s.patterns {
                if glob_match(p, channel) {
                    let frame = RespValue::Array(vec![
                        RespValue::bulk("pmessage"),
                        RespValue::Bulk(p.clone()),
                        RespValue::Bulk(channel.to_vec()),
                        RespValue::Bulk(payload.to_vec()),
                    ]);
                    if s.tx.send(frame.encode()).is_ok() {
                        count += 1;
                    }
                }
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pmessage_delivered_to_pattern_subscriber() {
        let broker = Broker::new();
        let id = next_conn_id();
        let mut rx = broker.register(id);
        broker.psubscribe(id, b"io.system.adapter.*");

        let n = broker.publish(b"io.system.adapter.hm-rpc.0.alive", b"{\"val\":true}");
        assert_eq!(n, 1);

        let frame = rx.recv().await.unwrap();
        let expected = RespValue::Array(vec![
            RespValue::bulk("pmessage"),
            RespValue::bulk("io.system.adapter.*"),
            RespValue::bulk("io.system.adapter.hm-rpc.0.alive"),
            RespValue::bulk("{\"val\":true}"),
        ])
        .encode();
        assert_eq!(frame, expected);
    }

    #[tokio::test]
    async fn no_delivery_when_pattern_mismatch() {
        let broker = Broker::new();
        let id = next_conn_id();
        let _rx = broker.register(id);
        broker.psubscribe(id, b"io.a.*");
        assert_eq!(broker.publish(b"io.b.x", b"v"), 0);
    }

    #[tokio::test]
    async fn exact_channel_message_frame() {
        let broker = Broker::new();
        let id = next_conn_id();
        let mut rx = broker.register(id);
        broker.subscribe(id, b"messagebox.system.adapter.javascript.0");
        let n = broker.publish(b"messagebox.system.adapter.javascript.0", b"payload");
        assert_eq!(n, 1);
        let frame = rx.recv().await.unwrap();
        assert_eq!(
            frame,
            RespValue::Array(vec![
                RespValue::bulk("message"),
                RespValue::bulk("messagebox.system.adapter.javascript.0"),
                RespValue::bulk("payload"),
            ])
            .encode()
        );
    }

    #[tokio::test]
    async fn unsubscribe_stops_delivery() {
        let broker = Broker::new();
        let id = next_conn_id();
        let _rx = broker.register(id);
        broker.psubscribe(id, b"io.*");
        assert_eq!(broker.publish(b"io.x", b"v"), 1);
        broker.punsubscribe(id, b"io.*");
        assert_eq!(broker.publish(b"io.x", b"v"), 0);
    }

    #[tokio::test]
    async fn remove_drops_subscriber() {
        let broker = Broker::new();
        let id = next_conn_id();
        let _rx = broker.register(id);
        broker.subscribe(id, b"c");
        broker.remove(id);
        assert_eq!(broker.publish(b"c", b"v"), 0);
    }
}
