//! Lua-Skript-Registry + native `evalsha`-Ausfuehrung fuer den Objects-Pfad.
//!
//! Views (filter/script/programs/variables/custom) laufen arg-basiert ueber
//! [`crate::views::eval_view`]. redlock (Primary-Host-Election) braucht die
//! Registry, weil `acquire`/`extend` argument-gleich sind (`[key, value, ms]`) und
//! sich nur in der Semantik unterscheiden — die Art wird beim `SCRIPT LOAD` am
//! Skript-Text klassifiziert.
//!
//! Hinweis: die `PX`-Ablaufzeit (ms) wird in Phase 0 nicht erzwungen (der KvStore
//! kennt keine TTL). Fuer die Single-Shim-Primary-Host-Wahl ist das ausreichend;
//! echte Lock-Expiry kommt mit der DDS-/Lifespan-QoS-Anbindung.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::broker::Broker;
use crate::resp::RespValue;
use crate::sha1::sha1_hex;
use crate::store::KvStore;
use crate::views::eval_view;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptKind {
    RedlockAcquire,
    RedlockExtend,
    RedlockRelease,
    View,
}

#[derive(Default)]
pub struct ScriptRegistry {
    map: Mutex<HashMap<String, ScriptKind>>,
}

impl ScriptRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registriert ein Skript per Text und liefert dessen SHA1 (wie `SCRIPT LOAD`).
    pub fn load(&self, text: &[u8]) -> String {
        let sha = sha1_hex(text);
        self.map.lock().unwrap().insert(sha.clone(), classify(text));
        sha
    }

    pub fn kind(&self, sha: &[u8]) -> Option<ScriptKind> {
        let key = String::from_utf8_lossy(sha).into_owned();
        self.map.lock().unwrap().get(&key).copied()
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn classify(text: &[u8]) -> ScriptKind {
    if contains(text, b"expired") {
        ScriptKind::RedlockRelease
    } else if contains(text, b"~= KEYS") {
        ScriptKind::RedlockExtend
    } else if contains(text, b"REDLOCK") {
        ScriptKind::RedlockAcquire
    } else {
        ScriptKind::View
    }
}

/// Beantwortet `SCRIPT LOAD`/`SCRIPT EXISTS`.
pub fn handle_script(cmd: &[Vec<u8>], reg: &ScriptRegistry) -> RespValue {
    if cmd.len() < 2 {
        return RespValue::Error("ERR wrong number of arguments for 'script' command".into());
    }
    match String::from_utf8_lossy(&cmd[1])
        .to_ascii_uppercase()
        .as_str()
    {
        "LOAD" => {
            if cmd.len() != 3 {
                return RespValue::Error("ERR wrong number of arguments for 'script|load'".into());
            }
            RespValue::Bulk(reg.load(&cmd[2]).into_bytes())
        }
        // 0 je Hash -> der Client laedt anschliessend per LOAD (das wir klassifizieren).
        "EXISTS" => RespValue::Array(cmd[2..].iter().map(|_| RespValue::Int(0)).collect()),
        _ => RespValue::ok(),
    }
}

/// Fuehrt `EVALSHA <sha> <numkeys> <keys...>` aus.
pub fn exec_evalsha(
    args: &[Vec<u8>],
    reg: &ScriptRegistry,
    store: &dyn KvStore,
    broker: &Broker,
) -> RespValue {
    if args.len() < 3 {
        return RespValue::Error("ERR wrong number of arguments for 'evalsha' command".into());
    }
    let keys = &args[3..];
    match reg.kind(&args[1]) {
        Some(ScriptKind::RedlockAcquire) => redlock_acquire(keys, store),
        Some(ScriptKind::RedlockExtend) => redlock_extend(keys, store),
        Some(ScriptKind::RedlockRelease) => redlock_release(keys, store, broker),
        // View oder unbekannte sha -> arg-basierte View-Erkennung.
        _ => eval_view(args, store),
    }
}

/// Fuehrt `EVAL <script> <numkeys> <keys...>` aus (inline-Lua statt evalsha).
/// Klassifiziert den Skript-Text direkt; bekannte Arten (redlock/View) laufen nativ,
/// alles andere (z. B. der Locale-Check des Controllers) liefert benignes nil — der
/// Controller toleriert das, statt einen Fehler zu sehen.
pub fn exec_eval(args: &[Vec<u8>], store: &dyn KvStore, broker: &Broker) -> RespValue {
    if args.len() < 3 {
        return RespValue::Error("ERR wrong number of arguments for 'eval' command".into());
    }
    let keys = &args[3..];
    match classify(&args[1]) {
        ScriptKind::RedlockAcquire => redlock_acquire(keys, store),
        ScriptKind::RedlockExtend => redlock_extend(keys, store),
        ScriptKind::RedlockRelease => redlock_release(keys, store, broker),
        ScriptKind::View => match eval_view(args, store) {
            // eval_view erkennt Views an numkeys+setns; ein nicht erkanntes inline-Skript
            // (Locale-Check etc.) -> nil statt Fehler.
            RespValue::Error(_) => RespValue::Null,
            other => other,
        },
    }
}

// redlock_acquire(key, value, ms): existiert key -> 0, sonst SET + 1.
fn redlock_acquire(keys: &[Vec<u8>], store: &dyn KvStore) -> RespValue {
    if keys.len() < 2 {
        return RespValue::Error("ERR redlock_acquire: zu wenige KEYS".into());
    }
    if store.exists(&keys[0]) {
        RespValue::Int(0)
    } else {
        store.set(&keys[0], keys[1].clone());
        RespValue::Int(1)
    }
}

// redlock_extend(key, value, ms): GET == value -> SET + 1, sonst 0.
fn redlock_extend(keys: &[Vec<u8>], store: &dyn KvStore) -> RespValue {
    if keys.len() < 2 {
        return RespValue::Error("ERR redlock_extend: zu wenige KEYS".into());
    }
    if store.get(&keys[0]).as_deref() == Some(keys[1].as_slice()) {
        store.set(&keys[0], keys[1].clone());
        RespValue::Int(1)
    } else {
        RespValue::Int(0)
    }
}

// redlock_release(key, value, dbid, message): GET == value -> DEL + expired-Event.
fn redlock_release(keys: &[Vec<u8>], store: &dyn KvStore, broker: &Broker) -> RespValue {
    if keys.len() < 4 {
        return RespValue::Error("ERR redlock_release: zu wenige KEYS".into());
    }
    if store.get(&keys[0]).as_deref() == Some(keys[1].as_slice()) {
        store.del(&keys[0]);
        let mut channel = b"__keyevent@".to_vec();
        channel.extend_from_slice(&keys[2]);
        channel.extend_from_slice(b"__:expired");
        broker.publish(&channel, &keys[3]);
    }
    RespValue::Null
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;

    const ACQUIRE: &[u8] =
        b"-- REDLOCK SCRIPT\nif redis.call(\"exists\", key) == 1 then return 0 end";
    const EXTEND: &[u8] =
        b"-- REDLOCK SCRIPT\nif redis.call(\"get\", key) ~= KEYS[2] then return 0 end";
    const RELEASE: &[u8] =
        b"-- REDLOCK SCRIPT\nredis.call(\"publish\", \"__keyevent@\"..\"expired\")";
    const VIEW: &[u8] = b"local result = redis.call(\"SCAN\", cursor)\ncjson.decode(obj)";

    fn cmd(parts: &[&[u8]]) -> Vec<Vec<u8>> {
        parts.iter().map(|p| p.to_vec()).collect()
    }

    #[test]
    fn classify_distinguishes_scripts() {
        assert_eq!(classify(ACQUIRE), ScriptKind::RedlockAcquire);
        assert_eq!(classify(EXTEND), ScriptKind::RedlockExtend);
        assert_eq!(classify(RELEASE), ScriptKind::RedlockRelease);
        assert_eq!(classify(VIEW), ScriptKind::View);
    }

    #[test]
    fn redlock_acquire_then_blocks_second() {
        let reg = ScriptRegistry::new();
        let store = MemStore::new();
        let broker = Broker::new();
        let sha = reg.load(ACQUIRE);
        let call = cmd(&[b"EVALSHA", sha.as_bytes(), b"3", b"lock", b"hostA", b"5000"]);
        assert_eq!(
            exec_evalsha(&call, &reg, &store, &broker),
            RespValue::Int(1)
        );
        // zweiter Versuch (auch anderer Host) scheitert, solange gehalten
        let call2 = cmd(&[b"EVALSHA", sha.as_bytes(), b"3", b"lock", b"hostB", b"5000"]);
        assert_eq!(
            exec_evalsha(&call2, &reg, &store, &broker),
            RespValue::Int(0)
        );
    }

    #[test]
    fn redlock_extend_only_for_owner() {
        let reg = ScriptRegistry::new();
        let store = MemStore::new();
        let broker = Broker::new();
        store.set(b"lock", b"hostA".to_vec());
        let ext = reg.load(EXTEND);
        let ok = cmd(&[b"EVALSHA", ext.as_bytes(), b"3", b"lock", b"hostA", b"5000"]);
        assert_eq!(exec_evalsha(&ok, &reg, &store, &broker), RespValue::Int(1));
        let nope = cmd(&[b"EVALSHA", ext.as_bytes(), b"3", b"lock", b"hostB", b"5000"]);
        assert_eq!(
            exec_evalsha(&nope, &reg, &store, &broker),
            RespValue::Int(0)
        );
    }

    #[test]
    fn redlock_release_deletes_and_publishes_expired() {
        let reg = ScriptRegistry::new();
        let store = MemStore::new();
        let broker = Broker::new();
        store.set(b"lock", b"hostA".to_vec());
        let id = crate::broker::next_conn_id();
        let mut rx = broker.register(id);
        broker.subscribe(id, b"__keyevent@0__:expired");

        let rel = reg.load(RELEASE);
        let call = cmd(&[
            b"EVALSHA",
            rel.as_bytes(),
            b"4",
            b"lock",
            b"hostA",
            b"0",
            b"lock",
        ]);
        assert_eq!(exec_evalsha(&call, &reg, &store, &broker), RespValue::Null);
        assert!(!store.exists(b"lock"), "Lock muss geloescht sein");
        let frame = rx.try_recv().expect("expired-Event erwartet");
        assert!(frame.windows(7).any(|w| w == b"expired"));
    }

    #[test]
    fn unknown_sha_falls_through_to_view() {
        let reg = ScriptRegistry::new();
        let store = MemStore::new();
        let broker = Broker::new();
        store.set(b"o.a", br#"{"type":"state"}"#.to_vec());
        // numkeys=6 -> filter-View, obwohl sha unbekannt ist.
        let call = cmd(&[
            b"EVALSHA",
            b"unknownsha",
            b"6",
            b"o.",
            b"",
            &[0xee, 0xa6, 0x99],
            b"state",
            b"0",
            b"x",
        ]);
        match exec_evalsha(&call, &reg, &store, &broker) {
            RespValue::Array(items) => assert_eq!(items.len(), 2),
            other => panic!("View-Array erwartet, war {other:?}"),
        }
    }

    #[test]
    fn eval_inline_redlock_and_benign_unknown() {
        let store = MemStore::new();
        let broker = Broker::new();
        // inline redlock_acquire
        let acq = cmd(&[b"EVAL", ACQUIRE, b"3", b"lock", b"hostA", b"5000"]);
        assert_eq!(exec_eval(&acq, &store, &broker), RespValue::Int(1));
        // unbekanntes inline-Skript (z. B. Locale-Check) -> nil statt Fehler
        let unknown = cmd(&[b"EVAL", b"return redis.call('something')", b"0"]);
        assert_eq!(exec_eval(&unknown, &store, &broker), RespValue::Null);
    }

    #[test]
    fn handle_script_load_returns_sha1_and_exists_zero() {
        let reg = ScriptRegistry::new();
        let loaded = handle_script(&cmd(&[b"SCRIPT", b"LOAD", b"abc"]), &reg);
        assert_eq!(
            loaded,
            RespValue::Bulk(b"a9993e364706816aba3e25717850c26c9cd0d89d".to_vec())
        );
        let exists = handle_script(&cmd(&[b"SCRIPT", b"EXISTS", b"h1", b"h2"]), &reg);
        assert_eq!(
            exists,
            RespValue::Array(vec![RespValue::Int(0), RespValue::Int(0)])
        );
    }
}
