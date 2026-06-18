//! Persistenter Durability-Cold-Tier (Feature `dds`): History via zeroDDS
//! `SqliteStore` (rusqlite bundled — keine System-Dep). Implementiert denselben
//! `History`-Trait wie der In-Memory-Hot-Ring und ist daher 1:1 in `Shared`
//! einsteckbar. Ueberlebt Neustarts (echte Persistenz).
//!
//! Mapping: ein ioBroker-State = ein Durability-Topic; per-State monoton steigende
//! `sequence`; State-`ts` (ms) -> `created_at` (SystemTime); Payload = State-JSON.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zerodds_durability_store::{Contract, DurabilitySample, DurabilityStore, Selector};
use zerodds_durability_store_sqlite::SqliteStore;

use crate::history::{History, Query, Sample};

pub struct SqliteHistory {
    store: SqliteStore,
    seq: Mutex<HashMap<Vec<u8>, u64>>,
}

impl SqliteHistory {
    pub fn open(path: &str) -> Result<Self, String> {
        let store = SqliteStore::open(path, Contract::keep_all()).map_err(|e| format!("{e:?}"))?;
        Ok(Self {
            store,
            seq: Mutex::new(HashMap::new()),
        })
    }

    pub fn in_memory() -> Result<Self, String> {
        let store =
            SqliteStore::open_in_memory(Contract::keep_all()).map_err(|e| format!("{e:?}"))?;
        Ok(Self {
            store,
            seq: Mutex::new(HashMap::new()),
        })
    }
}

fn ms_to_systime(ms: i64) -> SystemTime {
    if ms >= 0 {
        UNIX_EPOCH + Duration::from_millis(ms as u64)
    } else {
        UNIX_EPOCH
    }
}
fn systime_to_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl History for SqliteHistory {
    fn append(&self, id: &[u8], ts: i64, value: Vec<u8>) {
        let topic = String::from_utf8_lossy(id).into_owned();
        let sequence = {
            let mut seq = self.seq.lock().unwrap();
            let n = seq.entry(id.to_vec()).or_insert(0);
            *n += 1;
            *n
        };
        let sample = DurabilitySample {
            topic,
            instance_key: [0u8; 16], // ein Topic je State -> konstanter Key
            sequence,
            payload: value,
            created_at: ms_to_systime(ts),
        };
        let _ = self.store.store(sample); // best-effort; Fehler nicht fatal
    }

    fn query(&self, id: &[u8], q: &Query) -> Vec<Sample> {
        let topic = String::from_utf8_lossy(id).into_owned();
        let selector = Selector {
            time_from: q.start.map(ms_to_systime),
            time_to: q.end.map(ms_to_systime),
            limit: q.limit,
            ..Selector::default()
        };
        let Ok(page) = self.store.query(&topic, &selector) else {
            return Vec::new();
        };
        page.samples
            .into_iter()
            .map(|s| Sample {
                ts: systime_to_ms(s.created_at),
                value: s.payload,
            })
            .collect()
    }

    fn len(&self, id: &[u8]) -> usize {
        self.query(id, &Query::default()).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_query_roundtrip() {
        let h = SqliteHistory::in_memory().expect("sqlite");
        h.append(
            b"javascript.0.t",
            100,
            br#"{"val":1,"ack":true,"ts":100}"#.to_vec(),
        );
        h.append(
            b"javascript.0.t",
            200,
            br#"{"val":2,"ack":true,"ts":200}"#.to_vec(),
        );
        let all = h.query(b"javascript.0.t", &Query::default());
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].ts, 100);
        // Range
        let r = h.query(
            b"javascript.0.t",
            &Query {
                start: Some(150),
                end: Some(250),
                limit: None,
            },
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].ts, 200);
    }

    #[test]
    fn persists_across_reopen() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("dds4iob-hist-test-{}.sqlite", std::process::id()));
        let p = path.to_str().unwrap();
        let _ = std::fs::remove_file(p);
        {
            let h = SqliteHistory::open(p).expect("open");
            h.append(b"t.0.x", 1000, br#"{"val":42,"ts":1000}"#.to_vec());
        } // drop -> schliesst DB
        {
            let h2 = SqliteHistory::open(p).expect("reopen");
            let all = h2.query(b"t.0.x", &Query::default());
            assert_eq!(all.len(), 1, "Sample muss Neustart ueberleben");
            assert_eq!(all[0].ts, 1000);
        }
        let _ = std::fs::remove_file(p);
    }
}
