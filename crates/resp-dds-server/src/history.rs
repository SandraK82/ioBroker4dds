//! Zeitreihen-/History-Kern — die `getHistory`-Abstraktion, die heute auf drei
//! konkurrierende Adapter (history/sql/influxdb) verteilt ist. Hier als **eine**
//! getestete Abstraktion mit append + paginierter Range-Query, spiegelbildlich zur
//! paginierten Query-API des zeroDDS-Durability-Service (Tiered: Memory→SQLite→
//! DuckDB/Parquet). In-Memory-Ring je State; Cold-Tiering via zeroDDS-
//! `durability-store-{sqlite,lakehouse}` ist der Produktionspfad (Strategie/Plan).
//!
//! ioBroker-`getHistory(id, {start,end,count})` liefert Samples aufsteigend nach ts.

use std::collections::HashMap;
use std::sync::Mutex;

/// Ein historisiertes Sample: Zeitstempel (ms) + roher Wert (z. B. State-JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub ts: i64,
    pub value: Vec<u8>,
}

/// Optionen einer Abfrage (Teilmenge der ioBroker-getHistory-Optionen).
#[derive(Debug, Default, Clone, Copy)]
pub struct Query {
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// Maximale Anzahl zurückgegebener Samples (Pagination/Limit).
    pub limit: Option<usize>,
}

pub struct HistoryStore {
    /// Pro State eine nach ts aufsteigend gehaltene Sample-Liste.
    series: Mutex<HashMap<Vec<u8>, Vec<Sample>>>,
    /// Maximale Sample-Zahl je State (Hot-Ring); ältere fallen raus (→ Cold-Tier).
    max_per_id: usize,
}

impl HistoryStore {
    pub fn new(max_per_id: usize) -> Self {
        Self {
            series: Mutex::new(HashMap::new()),
            max_per_id: max_per_id.max(1),
        }
    }

    /// Hängt ein Sample an (typisch monoton steigende ts; out-of-order wird einsortiert).
    pub fn append(&self, id: &[u8], ts: i64, value: Vec<u8>) {
        let mut series = self.series.lock().unwrap();
        let buf = series.entry(id.to_vec()).or_default();
        if buf.last().map(|s| s.ts <= ts).unwrap_or(true) {
            buf.push(Sample { ts, value });
        } else {
            let pos = buf.partition_point(|s| s.ts <= ts);
            buf.insert(pos, Sample { ts, value });
        }
        // Hot-Ring begrenzen: älteste verwerfen.
        let overflow = buf.len().saturating_sub(self.max_per_id);
        if overflow > 0 {
            buf.drain(0..overflow);
        }
    }

    /// Liefert Samples im Bereich [start,end] aufsteigend, bis `limit`.
    pub fn query(&self, id: &[u8], q: &Query) -> Vec<Sample> {
        let series = self.series.lock().unwrap();
        let Some(buf) = series.get(id) else {
            return Vec::new();
        };
        let mut out: Vec<Sample> = buf
            .iter()
            .filter(|s| q.start.map(|st| s.ts >= st).unwrap_or(true))
            .filter(|s| q.end.map(|en| s.ts <= en).unwrap_or(true))
            .cloned()
            .collect();
        if let Some(limit) = q.limit {
            if out.len() > limit {
                // jüngste `limit` behalten (wie getHistory mit count)
                out.drain(0..out.len() - limit);
            }
        }
        out
    }

    pub fn len(&self, id: &[u8]) -> usize {
        self.series
            .lock()
            .unwrap()
            .get(id)
            .map(|b| b.len())
            .unwrap_or(0)
    }
}

use crate::store::KvStore;

/// History-Backend (einsteckbar): In-Memory-Hot-Ring (Default) ODER persistenter
/// SQLite-Cold-Tier (Feature `dds`, siehe `dds_history`).
pub trait History: Send + Sync {
    fn append(&self, id: &[u8], ts: i64, value: Vec<u8>);
    fn query(&self, id: &[u8], q: &Query) -> Vec<Sample>;
    fn len(&self, id: &[u8]) -> usize;
}

impl History for HistoryStore {
    fn append(&self, id: &[u8], ts: i64, value: Vec<u8>) {
        HistoryStore::append(self, id, ts, value);
    }
    fn query(&self, id: &[u8], q: &Query) -> Vec<Sample> {
        HistoryStore::query(self, id, q)
    }
    fn len(&self, id: &[u8]) -> usize {
        HistoryStore::len(self, id)
    }
}

/// Faengt einen State-SET fuer die Historisierung ein — aber nur, wenn das Objekt
/// (`cfg.o.<id>`) History aktiviert hat (`common.custom` nicht leer, wie ioBroker
/// history/sql/influx markieren). ts kommt aus dem State (`ts`-Feld).
pub fn capture_set(store: &dyn KvStore, history: &dyn History, key: &[u8], val: &[u8]) {
    let Some(id) = std::str::from_utf8(key)
        .ok()
        .and_then(|k| k.strip_prefix("io."))
    else {
        return;
    };
    if id.starts_with("messagebox") || id.starts_with("log.") || id.starts_with("system.") {
        return;
    }
    let Some(obj_raw) = store.get(format!("cfg.o.{id}").as_bytes()) else {
        return;
    };
    let Ok(obj) = serde_json::from_slice::<serde_json::Value>(&obj_raw) else {
        return;
    };
    let has_history = obj
        .get("common")
        .and_then(|c| c.get("custom"))
        .and_then(|c| c.as_object())
        .map(|m| !m.is_empty())
        .unwrap_or(false);
    if !has_history {
        return;
    }
    let Ok(state) = serde_json::from_slice::<serde_json::Value>(val) else {
        return;
    };
    let ts = state.get("ts").and_then(|t| t.as_i64()).unwrap_or(0);
    history.append(id.as_bytes(), ts, val.to_vec());
}

/// Beantwortet ein `getHistory`-sendTo (Durability-Service statt history-Adapter).
/// Gibt `Some((reply_channel, reply_payload))` zurueck, wenn das PUBLISH ein
/// getHistory ist — der Aufrufer publisht es an `messagebox.<from>`.
pub fn serve_get_history(history: &dyn History, cmd: &[Vec<u8>]) -> Option<(String, Vec<u8>)> {
    if cmd.len() != 3 {
        return None;
    }
    let channel = std::str::from_utf8(&cmd[1]).ok()?;
    if !channel.starts_with("messagebox.") {
        return None;
    }
    let msg: serde_json::Value = serde_json::from_slice(&cmd[2]).ok()?;
    if msg.get("command").and_then(|c| c.as_str()) != Some("getHistory") {
        return None;
    }
    let inner = msg.get("message")?;
    let id = inner.get("id").and_then(|i| i.as_str())?;
    let opt = inner.get("options");
    let q = Query {
        start: opt.and_then(|o| o.get("start")).and_then(|v| v.as_i64()),
        end: opt.and_then(|o| o.get("end")).and_then(|v| v.as_i64()),
        limit: opt
            .and_then(|o| o.get("count").or_else(|| o.get("limit")))
            .and_then(|v| v.as_u64())
            .map(|n| n as usize),
    };
    // Samples (gespeicherte State-JSONs) als result-Array.
    let result: Vec<serde_json::Value> = history
        .query(id.as_bytes(), &q)
        .into_iter()
        .filter_map(|s| serde_json::from_slice::<serde_json::Value>(&s.value).ok())
        .collect();

    let from = msg.get("from").and_then(|f| f.as_str()).unwrap_or("");
    let target = channel.strip_prefix("messagebox.").unwrap_or("");
    let mut callback = msg
        .get("callback")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    if let Some(o) = callback.as_object_mut() {
        o.insert("ack".into(), serde_json::json!(true));
    }
    let reply = serde_json::json!({
        "command": "getHistory",
        "from": target,
        "message": { "result": result, "error": null },
        "callback": callback,
        "_id": 0,
    });
    Some((
        format!("messagebox.{from}"),
        serde_json::to_vec(&reply).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;

    fn store() -> HistoryStore {
        let s = HistoryStore::new(1000);
        for ts in [100i64, 200, 300, 400, 500] {
            s.append(b"t.temp", ts, format!("{{\"val\":{ts}}}").into_bytes());
        }
        s
    }

    #[test]
    fn append_and_full_query() {
        let s = store();
        let all = s.query(b"t.temp", &Query::default());
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].ts, 100);
        assert_eq!(all[4].ts, 500);
    }

    #[test]
    fn range_query() {
        let s = store();
        let r = s.query(
            b"t.temp",
            &Query {
                start: Some(200),
                end: Some(400),
                limit: None,
            },
        );
        assert_eq!(
            r.iter().map(|s| s.ts).collect::<Vec<_>>(),
            vec![200, 300, 400]
        );
    }

    #[test]
    fn limit_keeps_newest() {
        let s = store();
        let r = s.query(
            b"t.temp",
            &Query {
                start: None,
                end: None,
                limit: Some(2),
            },
        );
        assert_eq!(r.iter().map(|s| s.ts).collect::<Vec<_>>(), vec![400, 500]);
    }

    #[test]
    fn unknown_id_empty() {
        let s = store();
        assert!(s.query(b"t.missing", &Query::default()).is_empty());
    }

    #[test]
    fn out_of_order_insert_sorted() {
        let s = HistoryStore::new(1000);
        s.append(b"x", 300, b"c".to_vec());
        s.append(b"x", 100, b"a".to_vec());
        s.append(b"x", 200, b"b".to_vec());
        let all = s.query(b"x", &Query::default());
        assert_eq!(
            all.iter().map(|s| s.ts).collect::<Vec<_>>(),
            vec![100, 200, 300]
        );
    }

    #[test]
    fn capture_only_history_enabled_states() {
        let store = MemStore::new();
        let hist = HistoryStore::new(1000);
        // history-aktiviert (common.custom nicht leer)
        store.set(
            b"cfg.o.t.0.temp",
            br#"{"type":"state","common":{"custom":{"history.0":{"enabled":true}}}}"#.to_vec(),
        );
        // nicht aktiviert
        store.set(
            b"cfg.o.t.0.plain",
            br#"{"type":"state","common":{}}"#.to_vec(),
        );
        capture_set(
            &store,
            &hist,
            b"io.t.0.temp",
            br#"{"val":21,"ack":true,"ts":1000}"#,
        );
        capture_set(
            &store,
            &hist,
            b"io.t.0.plain",
            br#"{"val":1,"ack":true,"ts":1000}"#,
        );
        assert_eq!(hist.len(b"t.0.temp"), 1);
        assert_eq!(hist.len(b"t.0.plain"), 0);
    }

    #[test]
    fn serve_get_history_replies_with_samples() {
        let hist = HistoryStore::new(1000);
        hist.append(
            b"javascript.0.t",
            100,
            br#"{"val":1,"ack":true,"ts":100}"#.to_vec(),
        );
        hist.append(
            b"javascript.0.t",
            200,
            br#"{"val":2,"ack":true,"ts":200}"#.to_vec(),
        );
        let cmd = vec![
            b"PUBLISH".to_vec(),
            b"messagebox.system.adapter.history.0".to_vec(),
            br#"{"command":"getHistory","message":{"id":"javascript.0.t","options":{"start":0,"end":300}},"from":"system.adapter.web.0","callback":{"id":7,"ack":false}}"#.to_vec(),
        ];
        let (channel, payload) = serve_get_history(&hist, &cmd).expect("getHistory served");
        assert_eq!(channel, "messagebox.system.adapter.web.0");
        let reply: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(reply["callback"]["ack"], serde_json::json!(true));
        assert_eq!(reply["callback"]["id"], serde_json::json!(7));
        let result = reply["message"]["result"].as_array().unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0]["val"], serde_json::json!(1));
    }

    #[test]
    fn serve_get_history_ignores_non_history_publish() {
        let hist = HistoryStore::new(10);
        let cmd = vec![
            b"PUBLISH".to_vec(),
            b"io.x".to_vec(),
            br#"{"val":1}"#.to_vec(),
        ];
        assert!(serve_get_history(&hist, &cmd).is_none());
    }

    #[test]
    fn hot_ring_caps_retention() {
        let s = HistoryStore::new(3);
        for ts in 1..=10 {
            s.append(b"x", ts, vec![ts as u8]);
        }
        let all = s.query(b"x", &Query::default());
        // nur die jüngsten 3
        assert_eq!(all.iter().map(|s| s.ts).collect::<Vec<_>>(), vec![8, 9, 10]);
    }
}
