//! Backend-Abstraktion. Phase 0 nutzt den In-Memory-`MemStore` als Test-Orakel;
//! das DDS-Backend implementiert spaeter denselben Trait (`KvStore`).

use std::collections::HashMap;
use std::sync::Mutex;

/// Schluessel-Wert-Kern, den der RESP-Dispatcher braucht. Bewusst klein gehalten:
/// genau die Operationen aus der gemessenen ioBroker-RESP-Oberflaeche.
pub trait KvStore: Send + Sync {
    fn set(&self, key: &[u8], val: Vec<u8>);
    fn get(&self, key: &[u8]) -> Option<Vec<u8>>;
    fn del(&self, key: &[u8]) -> bool;
    fn exists(&self, key: &[u8]) -> bool;
    /// Alle Keys, die auf das Redis-Glob-`pattern` passen.
    fn keys(&self, pattern: &[u8]) -> Vec<Vec<u8>>;
}

#[derive(Default)]
pub struct MemStore {
    map: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl KvStore for MemStore {
    fn set(&self, key: &[u8], val: Vec<u8>) {
        self.map.lock().unwrap().insert(key.to_vec(), val);
    }
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.map.lock().unwrap().get(key).cloned()
    }
    fn del(&self, key: &[u8]) -> bool {
        self.map.lock().unwrap().remove(key).is_some()
    }
    fn exists(&self, key: &[u8]) -> bool {
        self.map.lock().unwrap().contains_key(key)
    }
    fn keys(&self, pattern: &[u8]) -> Vec<Vec<u8>> {
        let map = self.map.lock().unwrap();
        map.keys()
            .filter(|k| glob_match(pattern, k))
            .cloned()
            .collect()
    }
}

/// Redis-Glob-Matching: `*` (beliebig viele), `?` (genau eins), `[set]`/`[^set]`,
/// `\` (Escape). Genau die Pattern-Semantik, die ioBroker fuer `KEYS`/`PSUBSCRIBE`
/// nutzt (z. B. `io.system.adapter.*`).
pub fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    glob_rec(pattern, text)
}

fn glob_rec(p: &[u8], t: &[u8]) -> bool {
    let mut pi = 0;
    let mut ti = 0;
    while pi < p.len() {
        match p[pi] {
            b'*' => {
                // greedy: probiere alle Resttexte
                if pi + 1 == p.len() {
                    return true;
                }
                let rest = &p[pi + 1..];
                for skip in ti..=t.len() {
                    if glob_rec(rest, &t[skip..]) {
                        return true;
                    }
                }
                return false;
            }
            b'?' => {
                if ti >= t.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            b'[' => {
                if ti >= t.len() {
                    return false;
                }
                let (matched, consumed) = match_class(&p[pi..], t[ti]);
                if !matched {
                    return false;
                }
                pi += consumed;
                ti += 1;
            }
            b'\\' if pi + 1 < p.len() => {
                if ti >= t.len() || t[ti] != p[pi + 1] {
                    return false;
                }
                pi += 2;
                ti += 1;
            }
            c => {
                if ti >= t.len() || t[ti] != c {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }
    ti == t.len()
}

/// Wertet eine `[...]`-Klasse am Anfang von `p` gegen `ch` aus.
/// Rueckgabe: (passt, verbrauchte Pattern-Bytes inkl. schliessender `]`).
fn match_class(p: &[u8], ch: u8) -> (bool, usize) {
    debug_assert_eq!(p[0], b'[');
    let mut i = 1;
    let negate = i < p.len() && p[i] == b'^';
    if negate {
        i += 1;
    }
    let mut matched = false;
    while i < p.len() && p[i] != b']' {
        // Range a-z
        if i + 2 < p.len() && p[i + 1] == b'-' && p[i + 2] != b']' {
            if p[i] <= ch && ch <= p[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if p[i] == ch {
                matched = true;
            }
            i += 1;
        }
    }
    let consumed = if i < p.len() { i + 1 } else { i }; // schliessende ]
    (matched ^ negate, consumed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_del_exists() {
        let s = MemStore::new();
        assert_eq!(s.get(b"k"), None);
        s.set(b"k", b"v".to_vec());
        assert_eq!(s.get(b"k"), Some(b"v".to_vec()));
        assert!(s.exists(b"k"));
        assert!(s.del(b"k"));
        assert!(!s.del(b"k"));
        assert!(!s.exists(b"k"));
    }

    #[test]
    fn glob_star_question_literal() {
        assert!(glob_match(b"*", b"anything"));
        assert!(glob_match(b"io.*", b"io.system.adapter.x"));
        assert!(!glob_match(b"io.*", b"states.x"));
        assert!(glob_match(b"a?c", b"abc"));
        assert!(!glob_match(b"a?c", b"ac"));
        assert!(glob_match(b"exact", b"exact"));
        assert!(!glob_match(b"exact", b"exac"));
    }

    #[test]
    fn glob_iobroker_pattern() {
        assert!(glob_match(
            b"io.system.adapter.hm-rpc.0.*",
            b"io.system.adapter.hm-rpc.0.info.connection"
        ));
        assert!(!glob_match(
            b"io.system.adapter.hm-rpc.0.*",
            b"io.system.adapter.hm-rpc.1.info.connection"
        ));
    }

    #[test]
    fn glob_char_class() {
        assert!(glob_match(b"item[0-9]", b"item5"));
        assert!(!glob_match(b"item[0-9]", b"itemx"));
        assert!(glob_match(b"item[^0-9]", b"itemx"));
        assert!(!glob_match(b"item[^0-9]", b"item5"));
    }

    #[test]
    fn keys_filters_by_pattern() {
        let s = MemStore::new();
        s.set(b"io.a.1", b"x".to_vec());
        s.set(b"io.a.2", b"x".to_vec());
        s.set(b"io.b.1", b"x".to_vec());
        let mut got = s.keys(b"io.a.*");
        got.sort();
        assert_eq!(got, vec![b"io.a.1".to_vec(), b"io.a.2".to_vec()]);
    }
}
