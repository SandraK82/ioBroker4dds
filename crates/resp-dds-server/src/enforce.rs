//! RESP-Shim als **erzwingendes ACL-Gateway** — schliesst die Luecke, dass RESP
//! keine Per-Command-Identitaet traegt und alle Adapter hinter einem Shim sonst
//! Vollzugriff haetten. Eine authentifizierte Verbindung traegt einen Grant; jedes
//! Storage-/Pub-Sub-Kommando wird dagegen geprueft (Least-Privilege).
//!
//! Quelle der Wahrheit sind dieselben Archetyp-Grants wie fuer die DDS-Security-
//! Permissions ([`crate::iob_security`]) — hier aber im **RESP-Key-Namespace**
//! (States `io.<id>`, Objekte `cfg.o.<id>`, Messagebox `messagebox.<id>`).
//! Aktiv nur bei [`SecurityProfile::Governed`]/`Regulated`; sonst null Reibung.

use crate::acl::{
    check_object_access, ObjectAcl, Subject, ACCESS_READ, ACCESS_WRITE, SYSTEM_ADMIN_GROUP,
    SYSTEM_ADMIN_USER,
};
use crate::store::{glob_match, KvStore};

// ===========================================================================
//  PER-TOPIC-ACL (datenorientiert): die Policy gehoert zum Objekt/Datum, nicht
//  zum Adapter. Beim Zugriff auf io.<id>/cfg.o.<id> wird die OBJEKT-EIGENE `acl`
//  (owner/ownerGroup/Permission-Bits) gegen die Verbindungs-Identitaet geprueft.
//  Das ist die eigentliche Antwort auf "per Topic, nicht per Adapter".
// ===========================================================================

/// Authentifizierte Identitaet einer Verbindung (aufgeloest aus system.user/group).
#[derive(Debug, Clone, Default)]
pub struct Principal {
    pub user: String,
    pub groups: Vec<String>,
}

impl Principal {
    fn is_admin(&self) -> bool {
        self.user == SYSTEM_ADMIN_USER || self.groups.iter().any(|g| g == SYSTEM_ADMIN_GROUP)
    }
}

/// Loest die Gruppen eines Users aus den `cfg.o.system.group.*`-Objekten auf.
pub fn resolve_principal(store: &dyn KvStore, user: &str) -> Principal {
    let mut groups = Vec::new();
    for key in store.keys(b"cfg.o.system.group.*") {
        if let Some(raw) = store.get(&key) {
            if let Ok(obj) = serde_json::from_slice::<serde_json::Value>(&raw) {
                let members = obj.get("common").and_then(|c| c.get("members")).and_then(|m| m.as_array());
                let is_member = members
                    .map(|arr| arr.iter().any(|m| m.as_str() == Some(user)))
                    .unwrap_or(false);
                if is_member {
                    if let Ok(id) = std::str::from_utf8(&key) {
                        groups.push(id.trim_start_matches("cfg.o.").to_string());
                    }
                }
            }
        }
    }
    Principal { user: user.to_string(), groups }
}

/// Mappt einen RESP-Key auf seinen Objekt-Key (Policy-Traeger). `None` = kein Objekt.
fn object_key(key: &[u8]) -> Option<Vec<u8>> {
    let s = std::str::from_utf8(key).ok()?;
    if let Some(id) = s.strip_prefix("io.") {
        Some(format!("cfg.o.{id}").into_bytes())
    } else if s.starts_with("cfg.o.") {
        Some(key.to_vec())
    } else {
        None // messagebox/log/… sind keine Objekte (RPC-Kanaele)
    }
}

/// Per-Topic-Pruefung: liest die ACL DES OBJEKTS und entscheidet fuer die Identitaet.
/// `None` = kein Objekt/keine ACL (Aufrufer entscheidet Default). `Some(bool)` = Entscheidung.
pub fn check_object_acl(store: &dyn KvStore, p: &Principal, key: &[u8], op: Op) -> Option<bool> {
    if p.is_admin() {
        return Some(true);
    }
    let obj_raw = store.get(&object_key(key)?)?;
    let obj: serde_json::Value = serde_json::from_slice(&obj_raw).ok()?;
    let aclv = obj.get("acl")?;
    let owner = aclv.get("owner").and_then(|v| v.as_str()).unwrap_or("");
    let owner_group = aclv.get("ownerGroup").and_then(|v| v.as_str()).unwrap_or("");
    // States nutzen acl.state (Fallback acl.object); Objekte acl.object.
    let is_state = key.starts_with(b"io.");
    let bits = if is_state {
        aclv.get("state").or_else(|| aclv.get("object"))
    } else {
        aclv.get("object")
    }
    .and_then(|v| v.as_u64())
    .unwrap_or(0) as u32;
    let flag = match op {
        Op::Read => ACCESS_READ,
        Op::Write => ACCESS_WRITE,
    };
    let acl = ObjectAcl { owner, owner_group, object_bits: bits };
    let subject = Subject { user: &p.user, groups: &p.groups };
    Some(check_object_access(&acl, &subject, flag))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Read,
    Write,
}

/// Erlaubte Topic-/Key-Muster einer Verbindung (RESP-Key-Namespace).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RespGrant {
    pub read: Vec<String>,
    pub write: Vec<String>,
}

/// Baut den Least-Privilege-Grant einer Adapter-Instanz in RESP-Key-Begriffen.
/// `archetype`-Anfangsbuchstabe A/B/C/D/E (aus dem Per-Adapter-Report).
pub fn resp_grant(adapter: &str, instance: u32, archetype: &str) -> RespGrant {
    let own = vec![
        format!("io.{adapter}.{instance}.*"),
        format!("cfg.o.{adapter}.{instance}.*"),
        format!("messagebox.{adapter}.{instance}.*"),
    ];
    let mut read = own.clone();
    read.push("cfg.o.system.config".into()); // Sprache/Einheiten read-only
    let write = own;

    match archetype.chars().next() {
        // Logic/Persister/Interface: breiter LESE-Zugriff, Schreiben bleibt eigener Baum.
        Some('B') | Some('C') | Some('D') => {
            read.push("io.*".into());
        }
        // Manager: liest System read-only.
        Some('E') => {
            read.push("io.*".into());
            read.push("cfg.o.system.*".into());
            read.push("cfg.o.*".into());
        }
        _ => {} // Producer: nur eigener Baum
    }
    RespGrant { read, write }
}

/// Admin-Grant (Voll-Zugriff) — fuer den Controller selbst / Setup.
pub fn admin_grant() -> RespGrant {
    RespGrant {
        read: vec!["*".into()],
        write: vec!["*".into()],
    }
}

fn covers(pattern: &[u8], target: &[u8]) -> bool {
    if pattern == target {
        return true;
    }
    if glob_match(pattern, target) {
        return true;
    }
    // Angefragtes Ziel ist selbst ein Muster (endet auf '*'): Grant muss den Praefix decken.
    if let Some(req_prefix) = target.strip_suffix(b"*") {
        if glob_match(pattern, req_prefix) {
            return true;
        }
        if let Some(grant_prefix) = pattern.strip_suffix(b"*") {
            return req_prefix.starts_with(grant_prefix);
        }
    }
    false
}

fn allowed(grant: &RespGrant, op: Op, target: &[u8]) -> bool {
    let patterns = match op {
        Op::Write => &grant.write,
        Op::Read => &grant.read,
    };
    patterns.iter().any(|p| covers(p.as_bytes(), target))
}

/// Prueft ein ganzes Kommando gegen den Grant. Control-/Skript-Kommandos sind frei
/// (sie tragen kein Datentopic); Storage/Pub-Sub werden geprueft.
pub fn check_command(grant: &RespGrant, name: &str, args: &[Vec<u8>]) -> bool {
    let key = |i: usize| args.get(i).map(|v| v.as_slice());
    match name {
        "SET" | "SETEX" => key(1).map(|k| allowed(grant, Op::Write, k)).unwrap_or(true),
        "DEL" => args[1..].iter().all(|k| allowed(grant, Op::Write, k)),
        "GET" | "EXISTS" | "MGET" => args[1..].iter().all(|k| allowed(grant, Op::Read, k)),
        "KEYS" => key(1).map(|k| allowed(grant, Op::Read, k)).unwrap_or(false),
        "SCAN" => {
            // SCAN <cursor> [MATCH <pat>] ... -> Muster nach MATCH, sonst "*"
            let mut pat: &[u8] = b"*";
            let mut i = 2;
            while i + 1 < args.len() {
                if args[i].eq_ignore_ascii_case(b"MATCH") {
                    pat = &args[i + 1];
                }
                i += 2;
            }
            allowed(grant, Op::Read, pat)
        }
        "PUBLISH" => key(1).map(|k| allowed(grant, Op::Write, k)).unwrap_or(true),
        "SUBSCRIBE" | "PSUBSCRIBE" => key(1).map(|k| allowed(grant, Op::Read, k)).unwrap_or(false),
        // Control/Skripte/Transaktion/Auth: kein Datentopic -> frei.
        _ => true,
    }
}

/// Liste der Daten-Zugriffe (Op + Key) eines Kommandos. Control/Skripte = leer (frei).
pub fn command_accesses(name: &str, args: &[Vec<u8>]) -> Vec<(Op, Vec<u8>)> {
    let one = |op| args.get(1).map(|k| vec![(op, k.clone())]).unwrap_or_default();
    let many = |op| args.get(1..).map(|ks| ks.iter().map(|k| (op, k.clone())).collect()).unwrap_or_default();
    match name {
        "SET" | "SETEX" => one(Op::Write),
        "DEL" => many(Op::Write),
        "GET" | "MGET" | "EXISTS" => many(Op::Read),
        "PUBLISH" => one(Op::Write),
        "SUBSCRIBE" | "PSUBSCRIBE" => one(Op::Read),
        // KEYS/SCAN = Aufzaehlung (kein Einzel-Topic); die danach folgenden GETs werden
        // per-Objekt geprueft. Control/Skripte: frei.
        _ => Vec::new(),
    }
}

/// Per-Topic-Gate: jedes Daten-Topic des Kommandos gegen die OBJEKT-EIGENE ACL.
/// Topics ohne Objekt-ACL (messagebox/log/…) sind fuer authentifizierte Principals frei.
pub fn permitted(store: &dyn KvStore, p: &Principal, name: &str, args: &[Vec<u8>]) -> bool {
    for (op, key) in command_accesses(name, args) {
        if check_object_acl(store, p, &key, op) == Some(false) {
            return false;
        }
    }
    true
}

/// Parst `AUTH <subject> [archetype]`. subject z. B. `iob.<adapter>.<instanz>`.
/// `system.user.admin`/`iob.admin` -> Admin-Grant.
pub fn grant_from_auth(args: &[Vec<u8>]) -> Option<RespGrant> {
    let subject = std::str::from_utf8(args.get(1)?).ok()?;
    if subject.contains("admin") {
        return Some(admin_grant());
    }
    let s = subject.strip_prefix("iob.").unwrap_or(subject);
    let mut parts = s.rsplitn(2, '.');
    let instance: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let adapter = parts.next().unwrap_or(s);
    let archetype = args
        .get(2)
        .and_then(|a| std::str::from_utf8(a).ok())
        .unwrap_or("A-Producer");
    Some(resp_grant(adapter, instance, archetype))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn producer_own_tree_only() {
        let g = resp_grant("hm-rpc", 0, "A-Producer");
        assert!(check_command(
            &g,
            "SET",
            &cmd(&["SET", "io.hm-rpc.0.temp", "{}"])
        ));
        assert!(check_command(
            &g,
            "SET",
            &cmd(&["SET", "cfg.o.hm-rpc.0.temp", "{}"])
        ));
        // Fremder Baum -> verboten
        assert!(!check_command(
            &g,
            "SET",
            &cmd(&["SET", "io.zigbee.0.x", "{}"])
        ));
        assert!(!check_command(
            &g,
            "GET",
            &cmd(&["GET", "cfg.o.system.user.admin"])
        ));
        // KEYS * (alles) -> verboten fuer Producer
        assert!(!check_command(&g, "KEYS", &cmd(&["KEYS", "*"])));
        // system.config read erlaubt
        assert!(check_command(
            &g,
            "GET",
            &cmd(&["GET", "cfg.o.system.config"])
        ));
    }

    #[test]
    fn logic_broad_read_not_write() {
        let g = resp_grant("javascript", 0, "B-Logic");
        assert!(check_command(&g, "GET", &cmd(&["GET", "io.zigbee.0.x"]))); // breiter Read
        assert!(check_command(
            &g,
            "PSUBSCRIBE",
            &cmd(&["PSUBSCRIBE", "io.zigbee.0.*"])
        ));
        assert!(!check_command(
            &g,
            "SET",
            &cmd(&["SET", "io.zigbee.0.x", "{}"])
        )); // kein Fremd-Write
        assert!(check_command(
            &g,
            "SET",
            &cmd(&["SET", "io.javascript.0.y", "{}"])
        )); // eigener Write
    }

    #[test]
    fn admin_full_access() {
        let g = admin_grant();
        assert!(check_command(&g, "KEYS", &cmd(&["KEYS", "*"])));
        assert!(check_command(
            &g,
            "SET",
            &cmd(&["SET", "cfg.o.system.user.admin", "{}"])
        ));
    }

    #[test]
    fn control_commands_free() {
        let g = resp_grant("hm-rpc", 0, "A-Producer");
        assert!(check_command(&g, "PING", &cmd(&["PING"])));
        assert!(check_command(&g, "EVALSHA", &cmd(&["EVALSHA", "sha", "0"])));
        assert!(check_command(&g, "INFO", &cmd(&["INFO"])));
    }

    #[test]
    fn auth_parsing() {
        assert_eq!(
            grant_from_auth(&cmd(&["AUTH", "iob.hm-rpc.0"])),
            Some(resp_grant("hm-rpc", 0, "A-Producer"))
        );
        assert_eq!(
            grant_from_auth(&cmd(&["AUTH", "system.user.admin"])),
            Some(admin_grant())
        );
        let logic = grant_from_auth(&cmd(&["AUTH", "iob.javascript.0", "B-Logic"])).unwrap();
        assert!(logic.read.contains(&"io.*".to_string()));
    }

    fn cmd(parts: &[&str]) -> Vec<Vec<u8>> {
        parts.iter().map(|p| p.as_bytes().to_vec()).collect()
    }

    // ---- Per-Topic-ACL (datenorientiert) ----------------------------------
    use crate::store::MemStore;

    fn seeded() -> MemStore {
        let s = MemStore::new();
        // Objekt mit EIGENER ACL: owner=alice, group=users; 0x664 = owner rw, group rw, others r.
        s.set(
            b"cfg.o.light.0.state",
            br#"{"type":"state","common":{"type":"boolean"},"acl":{"owner":"system.user.alice","ownerGroup":"system.group.users","object":1636,"state":1636}}"#.to_vec(),
        );
        // carol ist Mitglied von system.group.users.
        s.set(
            b"cfg.o.system.group.users",
            br#"{"type":"group","common":{"name":"Users","members":["system.user.carol"]}}"#.to_vec(),
        );
        s
    }

    #[test]
    fn per_topic_owner_group_others() {
        let s = seeded();
        let alice = Principal { user: "system.user.alice".into(), groups: vec![] };
        let bob = Principal { user: "system.user.bob".into(), groups: vec![] };
        let carol = resolve_principal(&s, "system.user.carol");
        assert!(carol.groups.contains(&"system.group.users".to_string()));

        // Dieselbe Topic-ACL entscheidet je Identitaet — NICHT per Adapter:
        assert_eq!(check_object_acl(&s, &alice, b"io.light.0.state", Op::Write), Some(true)); // owner
        assert_eq!(check_object_acl(&s, &carol, b"io.light.0.state", Op::Write), Some(true)); // group rw
        assert_eq!(check_object_acl(&s, &bob, b"io.light.0.state", Op::Write), Some(false)); // others: kein write
        assert_eq!(check_object_acl(&s, &bob, b"io.light.0.state", Op::Read), Some(true)); // others: read
    }

    #[test]
    fn admin_bypasses_object_acl() {
        let s = seeded();
        let admin = Principal { user: "system.user.admin".into(), groups: vec![] };
        assert_eq!(check_object_acl(&s, &admin, b"io.light.0.state", Op::Write), Some(true));
    }

    #[test]
    fn no_object_acl_is_none() {
        let s = seeded();
        let bob = Principal { user: "system.user.bob".into(), groups: vec![] };
        // Kein Objekt -> kein per-Topic-Verdikt (Aufrufer-Default).
        assert_eq!(check_object_acl(&s, &bob, b"io.unknown.0.x", Op::Write), None);
        assert_eq!(check_object_acl(&s, &bob, b"messagebox.x", Op::Write), None);
    }

    #[test]
    fn permitted_gates_per_topic() {
        let s = seeded();
        let bob = Principal { user: "system.user.bob".into(), groups: vec![] };
        assert!(!permitted(&s, &bob, "SET", &cmd(&["SET", "io.light.0.state", "true"]))); // others kein write
        assert!(permitted(&s, &bob, "GET", &cmd(&["GET", "io.light.0.state"]))); // others read ok
        // messagebox (kein Objekt) -> frei fuer authentifizierte
        assert!(permitted(&s, &bob, "PUBLISH", &cmd(&["PUBLISH", "messagebox.x", "{}"])));
    }
}
