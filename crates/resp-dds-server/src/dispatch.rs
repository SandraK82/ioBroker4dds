//! Bildet ein geparstes RESP-Kommando auf den Store ab und erzeugt die Antwort.
//! Storage- und Control-Kommandos sind hier vollstaendig; Pub/Sub-Auslieferung
//! wird in der async Server-Schicht ergaenzt (hier nur protokollkorrekte Bestaetigung).

use crate::resp::{Command, RespValue};
use crate::store::KvStore;

/// Ergebnis eines Kommandos: Antwortwert + ob die Verbindung geschlossen werden soll.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub reply: RespValue,
    pub close: bool,
}

impl Outcome {
    fn reply(reply: RespValue) -> Self {
        Outcome {
            reply,
            close: false,
        }
    }
}

fn upper(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_ascii_uppercase()
}

fn wrong_args(cmd: &str) -> Outcome {
    Outcome::reply(RespValue::Error(format!(
        "ERR wrong number of arguments for '{}' command",
        cmd.to_ascii_lowercase()
    )))
}

/// Fuehrt ein Kommando aus. `args[0]` ist der Kommandoname.
pub fn dispatch(args: &Command, store: &dyn KvStore) -> Outcome {
    if args.is_empty() {
        return Outcome::reply(RespValue::Error("ERR empty command".into()));
    }
    match upper(&args[0]).as_str() {
        "PING" => Outcome::reply(if args.len() == 2 {
            RespValue::Bulk(args[1].clone())
        } else {
            RespValue::Simple("PONG".into())
        }),
        "QUIT" => Outcome {
            reply: RespValue::ok(),
            close: true,
        },
        "SET" => {
            if args.len() != 3 {
                return wrong_args("set");
            }
            store.set(&args[1], args[2].clone());
            Outcome::reply(RespValue::ok())
        }
        // SETEX key ttl value — ttl (Lifespan) wird in Phase 1 an QoS gemappt; hier gespeichert.
        "SETEX" => {
            if args.len() != 4 {
                return wrong_args("setex");
            }
            store.set(&args[1], args[3].clone());
            Outcome::reply(RespValue::ok())
        }
        "GET" => {
            if args.len() != 2 {
                return wrong_args("get");
            }
            Outcome::reply(match store.get(&args[1]) {
                Some(v) => RespValue::Bulk(v),
                None => RespValue::Null,
            })
        }
        "MGET" => {
            if args.len() < 2 {
                return wrong_args("mget");
            }
            let items = args[1..]
                .iter()
                .map(|k| match store.get(k) {
                    Some(v) => RespValue::Bulk(v),
                    None => RespValue::Null,
                })
                .collect();
            Outcome::reply(RespValue::Array(items))
        }
        "DEL" => {
            if args.len() < 2 {
                return wrong_args("del");
            }
            let n = args[1..].iter().filter(|k| store.del(k)).count();
            Outcome::reply(RespValue::Int(n as i64))
        }
        "EXISTS" => {
            if args.len() < 2 {
                return wrong_args("exists");
            }
            let n = args[1..].iter().filter(|k| store.exists(k)).count();
            Outcome::reply(RespValue::Int(n as i64))
        }
        "KEYS" => {
            if args.len() != 2 {
                return wrong_args("keys");
            }
            let items = store
                .keys(&args[1])
                .into_iter()
                .map(RespValue::Bulk)
                .collect();
            Outcome::reply(RespValue::Array(items))
        }
        // SCAN <cursor> [MATCH <pat>] [COUNT <n>] [TYPE <t>] — single-shot: liefert alle
        // Treffer mit Cursor "0" (der Client iteriert bis Cursor "0"). Powert den
        // Objects-View-Fallback (_getKeysViaScan) und Verzeichnis-Operationen.
        "SCAN" => {
            if args.len() < 2 {
                return wrong_args("scan");
            }
            let mut pattern: Vec<u8> = b"*".to_vec();
            let mut i = 2;
            while i + 1 < args.len() {
                if upper(&args[i]) == "MATCH" {
                    pattern = args[i + 1].clone();
                }
                i += 2;
            }
            let keys = store
                .keys(&pattern)
                .into_iter()
                .map(RespValue::Bulk)
                .collect();
            Outcome::reply(RespValue::Array(vec![
                RespValue::bulk("0"),
                RespValue::Array(keys),
            ]))
        }
        // SCRIPT (LOAD/EXISTS) und EVALSHA werden in der Server-Schicht behandelt
        // (Skript-Registry + Broker), siehe crate::scripts.
        // Pub/Sub (PUBLISH/SUBSCRIBE/PSUBSCRIBE/UNSUBSCRIBE/PUNSUBSCRIBE) wird in der
        // Server-Schicht behandelt, die Zugriff auf den Broker + die Verbindung hat.
        // Control: lokal beantwortet, kein Backend.
        "INFO" => Outcome::reply(RespValue::Bulk(
            b"# Server\r\nredis_version:7.0.0-zerodds-shim\r\n".to_vec(),
        )),
        "CONFIG" => {
            // CONFIG GET <param> -> leeres Array; sonst OK.
            if args.len() >= 2 && upper(&args[1]) == "GET" {
                Outcome::reply(RespValue::Array(vec![]))
            } else {
                Outcome::reply(RespValue::ok())
            }
        }
        "CLIENT" => Outcome::reply(RespValue::ok()),
        other => Outcome::reply(RespValue::Error(format!(
            "ERR unknown command '{}'",
            other.to_ascii_lowercase()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;

    fn c(parts: &[&[u8]]) -> Command {
        parts.iter().map(|p| p.to_vec()).collect()
    }

    #[test]
    fn set_then_get() {
        let s = MemStore::new();
        assert_eq!(
            dispatch(&c(&[b"SET", b"k", b"v"]), &s).reply,
            RespValue::ok()
        );
        assert_eq!(
            dispatch(&c(&[b"GET", b"k"]), &s).reply,
            RespValue::Bulk(b"v".to_vec())
        );
        assert_eq!(
            dispatch(&c(&[b"GET", b"missing"]), &s).reply,
            RespValue::Null
        );
    }

    #[test]
    fn mget_mixed() {
        let s = MemStore::new();
        s.set(b"a", b"1".to_vec());
        assert_eq!(
            dispatch(&c(&[b"MGET", b"a", b"b"]), &s).reply,
            RespValue::Array(vec![RespValue::Bulk(b"1".to_vec()), RespValue::Null])
        );
    }

    #[test]
    fn del_and_exists_count() {
        let s = MemStore::new();
        s.set(b"a", b"1".to_vec());
        s.set(b"b", b"2".to_vec());
        assert_eq!(
            dispatch(&c(&[b"EXISTS", b"a", b"b", b"c"]), &s).reply,
            RespValue::Int(2)
        );
        assert_eq!(
            dispatch(&c(&[b"DEL", b"a", b"c"]), &s).reply,
            RespValue::Int(1)
        );
    }

    #[test]
    fn keys_pattern() {
        let s = MemStore::new();
        s.set(b"io.x", b"1".to_vec());
        s.set(b"io.y", b"1".to_vec());
        s.set(b"other", b"1".to_vec());
        let reply = dispatch(&c(&[b"KEYS", b"io.*"]), &s).reply;
        if let RespValue::Array(items) = reply {
            assert_eq!(items.len(), 2);
        } else {
            panic!("Array erwartet");
        }
    }

    #[test]
    fn setex_stores_value() {
        let s = MemStore::new();
        dispatch(&c(&[b"SETEX", b"k", b"60", b"v"]), &s);
        assert_eq!(
            dispatch(&c(&[b"GET", b"k"]), &s).reply,
            RespValue::Bulk(b"v".to_vec())
        );
    }

    #[test]
    fn quit_closes() {
        let s = MemStore::new();
        let o = dispatch(&c(&[b"QUIT"]), &s);
        assert!(o.close);
        assert_eq!(o.reply, RespValue::ok());
    }

    #[test]
    fn ping_pong_and_echo() {
        let s = MemStore::new();
        assert_eq!(
            dispatch(&c(&[b"PING"]), &s).reply,
            RespValue::Simple("PONG".into())
        );
        assert_eq!(
            dispatch(&c(&[b"PING", b"hi"]), &s).reply,
            RespValue::Bulk(b"hi".to_vec())
        );
    }

    #[test]
    fn wrong_arity_errors() {
        let s = MemStore::new();
        matches!(dispatch(&c(&[b"SET", b"k"]), &s).reply, RespValue::Error(_));
        matches!(dispatch(&c(&[b"GET"]), &s).reply, RespValue::Error(_));
    }

    #[test]
    fn unknown_command_errors() {
        let s = MemStore::new();
        match dispatch(&c(&[b"FLUSHALL"]), &s).reply {
            RespValue::Error(e) => assert!(e.contains("unknown")),
            _ => panic!("Error erwartet"),
        }
    }

    #[test]
    fn scan_returns_cursor_zero_and_matches() {
        let s = MemStore::new();
        s.set(b"io.x", b"1".to_vec());
        s.set(b"io.y", b"1".to_vec());
        s.set(b"other", b"1".to_vec());
        let reply = dispatch(
            &c(&[b"SCAN", b"0", b"MATCH", b"io.*", b"COUNT", b"250"]),
            &s,
        )
        .reply;
        match reply {
            RespValue::Array(items) => {
                assert_eq!(items[0], RespValue::bulk("0"), "Cursor 0 erwartet");
                match &items[1] {
                    RespValue::Array(keys) => assert_eq!(keys.len(), 2),
                    _ => panic!("Key-Array erwartet"),
                }
            }
            _ => panic!("Array erwartet"),
        }
    }

    #[test]
    fn case_insensitive_command() {
        let s = MemStore::new();
        assert_eq!(
            dispatch(&c(&[b"set", b"k", b"v"]), &s).reply,
            RespValue::ok()
        );
        assert_eq!(
            dispatch(&c(&[b"Get", b"k"]), &s).reply,
            RespValue::Bulk(b"v".to_vec())
        );
    }
}
