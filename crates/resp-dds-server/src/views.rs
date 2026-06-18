//! Native Ausfuehrung der ioBroker-Objects-Views (ersetzt die Lua-View-Skripte,
//! die der Controller per `evalsha` aufruft). Die View wird **sha-unabhaengig**
//! an `numkeys` + dem set-Namespace-Argument erkannt — robust gegen Skript-Versionen.
//!
//! evalsha-Vertrag (aus `objectsInRedisClient.ts`):
//! - `filter`  numkeys=6: KEYS=[objNs, startkey, endkey, type, cursor, setns]
//! - sonstige  numkeys=5: KEYS=[objNs, startkey, endkey, cursor, setns]
//!     - setns endet auf `object.common.custom` -> custom-View
//!     - setns enthaelt `object.type.<T>`       -> Typ-Filter <T>
//!
//! Ergebnis spiegelt das Lua `{ rep, cursor }`: `[[obj-json...], "0"]`. Der Client
//! liest `objs[0]` als Liste und `objs[1]` als Cursor (single-shot -> "0").

use crate::resp::RespValue;
use crate::store::KvStore;

enum View {
    /// Objekte mit `obj.type == type_` im Key-Range.
    Type {
        objns: Vec<u8>,
        start: Vec<u8>,
        end: Vec<u8>,
        type_: Vec<u8>,
    },
    /// Objekte mit vorhandenem `obj.common.custom` im Key-Range.
    Custom {
        objns: Vec<u8>,
        start: Vec<u8>,
        end: Vec<u8>,
    },
    Unknown,
}

fn ends_with(hay: &[u8], suffix: &[u8]) -> bool {
    hay.len() >= suffix.len() && &hay[hay.len() - suffix.len()..] == suffix
}

/// Findet `needle` in `hay` und liefert den Teil dahinter.
fn after<'a>(hay: &'a [u8], needle: &[u8]) -> Option<&'a [u8]> {
    hay.windows(needle.len())
        .position(|w| w == needle)
        .map(|p| &hay[p + needle.len()..])
}

fn classify(numkeys: usize, keys: &[Vec<u8>]) -> View {
    if numkeys == 6 && keys.len() >= 4 {
        return View::Type {
            objns: keys[0].clone(),
            start: keys[1].clone(),
            end: keys[2].clone(),
            type_: keys[3].clone(),
        };
    }
    if numkeys == 5 && keys.len() >= 5 {
        let setns = &keys[4];
        if ends_with(setns, b"object.common.custom") {
            return View::Custom {
                objns: keys[0].clone(),
                start: keys[1].clone(),
                end: keys[2].clone(),
            };
        }
        if let Some(t) = after(setns, b"object.type.") {
            return View::Type {
                objns: keys[0].clone(),
                start: keys[1].clone(),
                end: keys[2].clone(),
                type_: t.to_vec(),
            };
        }
    }
    View::Unknown
}

/// Fuehrt eine View-`evalsha` aus. `args` = volles Kommando `[EVALSHA, sha, numkeys, k1..]`.
pub fn eval_view(args: &[Vec<u8>], store: &dyn KvStore) -> RespValue {
    if args.len() < 3 {
        return RespValue::Error("ERR wrong number of arguments for 'evalsha' command".into());
    }
    let numkeys = match std::str::from_utf8(&args[2])
        .ok()
        .and_then(|s| s.parse().ok())
    {
        Some(n) => n,
        None => return RespValue::Error("ERR invalid numkeys".into()),
    };
    let keys = &args[3..];
    match classify(numkeys, keys) {
        View::Type {
            objns,
            start,
            end,
            type_,
        } => run(store, &objns, &start, &end, |v| {
            v.get("type").and_then(|t| t.as_str()).map(|s| s.as_bytes()) == Some(type_.as_slice())
        }),
        View::Custom { objns, start, end } => run(store, &objns, &start, &end, |v| {
            v.get("common")
                .and_then(|c| c.get("custom"))
                .map(|x| !x.is_null())
                .unwrap_or(false)
        }),
        // redlock_* und unbekannte Skripte: noch nicht implementiert (Schritt C).
        // Klarer Fehler statt stillem Falschverhalten.
        View::Unknown => RespValue::Error(
            "ERR evalsha: unbekanntes Skript (redlock/locks folgen in Schritt C)".into(),
        ),
    }
}

fn run(
    store: &dyn KvStore,
    objns: &[u8],
    start: &[u8],
    end: &[u8],
    pred: impl Fn(&serde_json::Value) -> bool,
) -> RespValue {
    let mut arg_start = objns.to_vec();
    arg_start.extend_from_slice(start);
    let mut arg_end = objns.to_vec();
    arg_end.extend_from_slice(end);
    let mut pattern = objns.to_vec();
    pattern.push(b'*');

    let mut keys = store.keys(&pattern);
    keys.sort();

    let mut rep = Vec::new();
    for key in keys {
        if key.as_slice() >= arg_start.as_slice() && key.as_slice() < arg_end.as_slice() {
            if let Some(val) = store.get(&key) {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&val) {
                    if pred(&v) {
                        rep.push(RespValue::Bulk(val));
                    }
                }
            }
        }
    }
    RespValue::Array(vec![RespValue::Array(rep), RespValue::bulk("0")])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;

    fn cmd(parts: &[&[u8]]) -> Vec<Vec<u8>> {
        parts.iter().map(|p| p.to_vec()).collect()
    }

    // 香 als UTF-8 (Default-endkey von ioBroker).
    const UNI_END: &[u8] = &[0xee, 0xa6, 0x99];

    fn unwrap_rows(reply: RespValue) -> Vec<Vec<u8>> {
        match reply {
            RespValue::Array(items) => {
                assert_eq!(items[1], RespValue::bulk("0"), "Cursor 0 erwartet");
                match &items[0] {
                    RespValue::Array(rows) => rows
                        .iter()
                        .map(|r| match r {
                            RespValue::Bulk(b) => b.clone(),
                            _ => panic!("Bulk erwartet"),
                        })
                        .collect(),
                    _ => panic!("Zeilen-Array erwartet"),
                }
            }
            other => panic!("Array erwartet, war {other:?}"),
        }
    }

    #[test]
    fn type_view_filters_by_object_type() {
        let s = MemStore::new();
        s.set(b"o.a", br#"{"type":"state","common":{}}"#.to_vec());
        s.set(b"o.b", br#"{"type":"device"}"#.to_vec());
        s.set(b"o.c", br#"{"type":"state"}"#.to_vec());
        // numkeys=6 -> filter: [objNs, start, end, type, cursor, setns]
        let args = cmd(&[
            b"EVALSHA",
            b"deadbeefsha",
            b"6",
            b"o.",
            b"",
            UNI_END,
            b"state",
            b"0",
            b"meta.sets.object.type.state",
        ]);
        let rows = unwrap_rows(eval_view(&args, &s));
        assert_eq!(rows.len(), 2, "nur die zwei state-Objekte");
        assert!(rows.iter().all(|r| r.windows(7).any(|w| w == b"\"state\"")));
    }

    #[test]
    fn custom_view_selects_objects_with_common_custom() {
        let s = MemStore::new();
        s.set(
            b"o.x",
            br#"{"type":"state","common":{"custom":{"history.0":{"enabled":true}}}}"#.to_vec(),
        );
        s.set(b"o.y", br#"{"type":"state","common":{}}"#.to_vec());
        // numkeys=5 -> [objNs, start, end, cursor, setns(object.common.custom)]
        let args = cmd(&[
            b"EVALSHA",
            b"sha",
            b"5",
            b"o.",
            b"",
            UNI_END,
            b"0",
            b"meta.sets.object.common.custom",
        ]);
        let rows = unwrap_rows(eval_view(&args, &s));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].windows(6).any(|w| w == b"custom"));
    }

    #[test]
    fn type_view_respects_key_range() {
        let s = MemStore::new();
        s.set(b"o.aaa", br#"{"type":"state"}"#.to_vec());
        s.set(b"o.zzz", br#"{"type":"state"}"#.to_vec());
        // Range [o.m, o.t) schliesst aaa und zzz aus.
        let args = cmd(&[
            b"EVALSHA",
            b"sha",
            b"6",
            b"o.",
            b"m",
            b"t",
            b"state",
            b"0",
            b"x.object.type.state",
        ]);
        let rows = unwrap_rows(eval_view(&args, &s));
        assert_eq!(rows.len(), 0, "ausserhalb des Key-Range");
    }

    #[test]
    fn unknown_script_errors_clearly() {
        let s = MemStore::new();
        let args = cmd(&[b"EVALSHA", b"redlocksha", b"1", b"lock.key"]);
        match eval_view(&args, &s) {
            RespValue::Error(e) => assert!(e.contains("redlock") || e.contains("unbekannt")),
            _ => panic!("Error erwartet"),
        }
    }
}
