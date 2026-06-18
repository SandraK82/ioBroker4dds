//! State-Wert-Validierung gegen `common` einer Objekt-Definition — die Regeln, die
//! ioBroker zwar kennt (`performStrictObjectCheck`), aber heute nicht bus-seitig
//! erzwingt. Kern für die graduelle Durchsetzung `off → warn → enforce` (Phase 2).
//!
//! Semantik 1:1 aus `packages/adapter/src/lib/adapter/validator.ts`:
//! - Typen: number/string/boolean/array/object/json/mixed
//! - array/object/json müssen als **String** (stringified) gesetzt werden
//! - mixed akzeptiert alles ausser JS-`object`
//! - Typ-Mismatch = Fehler; min/max-Verletzung = Warnung; fehlendes `common.type` = Warnung
//! - `null` (State löschen) ist immer erlaubt

use crate::store::KvStore;
use serde_json::Value;

/// Graduelle Durchsetzung der Schema-Validierung (Strategie: off→warn→enforce).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Keine Validierung (Default — null Verhaltensänderung, Drop-in).
    #[default]
    Off,
    /// Verstöße werden geloggt, SET geht trotzdem durch.
    Warn,
    /// Typ-Verstöße (Error) lehnen den SET ab.
    Enforce,
}

impl Mode {
    pub fn parse(s: &str) -> Self {
        match s {
            "warn" => Mode::Warn,
            "enforce" => Mode::Enforce,
            _ => Mode::Off,
        }
    }
    /// Liest den Modus aus `RESP_VALIDATE` (Default Off).
    pub fn from_env() -> Self {
        Mode::parse(&std::env::var("RESP_VALIDATE").unwrap_or_default())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Severity {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    pub severity: Severity,
    pub message: Option<String>,
}

impl Verdict {
    fn ok() -> Self {
        Verdict {
            severity: Severity::Ok,
            message: None,
        }
    }
    fn warn(m: impl Into<String>) -> Self {
        Verdict {
            severity: Severity::Warn,
            message: Some(m.into()),
        }
    }
    fn error(m: impl Into<String>) -> Self {
        Verdict {
            severity: Severity::Error,
            message: Some(m.into()),
        }
    }
    pub fn is_ok(&self) -> bool {
        self.severity == Severity::Ok
    }
}

/// JS-`typeof`-Semantik für einen JSON-Wert (Array/Object/null → "object").
fn js_typeof(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) | Value::Object(_) | Value::Null => "object",
    }
}

/// Validiert `val` gegen das `common`-Objekt einer State-Definition.
pub fn validate_state_value(common: &Value, val: &Value) -> Verdict {
    // null = State löschen -> immer erlaubt.
    if val.is_null() {
        return Verdict::ok();
    }
    let ctype = match common.get("type").and_then(|t| t.as_str()) {
        Some(t) => t,
        None => return Verdict::warn("Object is missing required property 'common.type'"),
    };
    let jstype = js_typeof(val);

    let type_ok = (ctype == "mixed" && jstype != "object")
        || (ctype != "object" && ctype == jstype)
        || (ctype == "array" && jstype == "string")
        || (ctype == "json" && jstype == "string")
        || (ctype == "object" && jstype == "string");

    if !type_ok {
        let expected = if ctype == "mixed" {
            "one of type string/number/boolean".to_string()
        } else if matches!(ctype, "array" | "object" | "json") {
            format!("stringified type '{ctype}'")
        } else {
            format!("type '{ctype}'")
        };
        return Verdict::error(format!("expected {expected} but received '{jstype}'"));
    }

    // min/max nur für Zahlen -> Warnung (wie ioBroker).
    if let Some(n) = val.as_f64() {
        if let Some(max) = common.get("max").and_then(Value::as_f64) {
            if n > max {
                return Verdict::warn(format!("value {n} greater than max {max}"));
            }
        }
        if let Some(min) = common.get("min").and_then(Value::as_f64) {
            if n < min {
                return Verdict::warn(format!("value {n} less than min {min}"));
            }
        }
    }
    Verdict::ok()
}

/// Validiert einen State-SET gegen das zugehörige Objekt: `io.<id>` (State) →
/// `cfg.o.<id>` (Objekt-Definition). Liefert `Some(Verdict)`, wenn validiert wurde,
/// sonst `None` (kein State / kein State-Objekt / nicht parsebar).
pub fn validate_set(store: &dyn KvStore, key: &[u8], val: &[u8]) -> Option<Verdict> {
    let id = std::str::from_utf8(key).ok()?.strip_prefix("io.")?;
    if id.starts_with("messagebox") || id.starts_with("log.") || id.starts_with("system.") {
        return None;
    }
    let obj_raw = store.get(format!("cfg.o.{id}").as_bytes())?;
    let obj: Value = serde_json::from_slice(&obj_raw).ok()?;
    if obj.get("type").and_then(|t| t.as_str()) != Some("state") {
        return None;
    }
    let common = obj.get("common")?;
    let state: Value = serde_json::from_slice(val).ok()?;
    let v = state.get("val")?;
    Some(validate_state_value(common, v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;
    use serde_json::json;

    fn common(t: &str) -> Value {
        json!({ "type": t })
    }

    #[test]
    fn matching_primitive_types_ok() {
        assert!(validate_state_value(&common("number"), &json!(42)).is_ok());
        assert!(validate_state_value(&common("string"), &json!("hi")).is_ok());
        assert!(validate_state_value(&common("boolean"), &json!(true)).is_ok());
    }

    #[test]
    fn wrong_type_is_error() {
        assert_eq!(
            validate_state_value(&common("number"), &json!("42")).severity,
            Severity::Error
        );
        assert_eq!(
            validate_state_value(&common("boolean"), &json!(1)).severity,
            Severity::Error
        );
        assert_eq!(
            validate_state_value(&common("string"), &json!(5)).severity,
            Severity::Error
        );
    }

    #[test]
    fn array_object_json_require_string() {
        assert!(validate_state_value(&common("array"), &json!("[1,2,3]")).is_ok());
        assert!(validate_state_value(&common("json"), &json!("{\"a\":1}")).is_ok());
        // echtes Array/Objekt (nicht stringified) -> Fehler
        assert_eq!(
            validate_state_value(&common("array"), &json!([1, 2, 3])).severity,
            Severity::Error
        );
        assert_eq!(
            validate_state_value(&common("object"), &json!({"a": 1})).severity,
            Severity::Error
        );
    }

    #[test]
    fn mixed_accepts_primitives_not_object() {
        assert!(validate_state_value(&common("mixed"), &json!(42)).is_ok());
        assert!(validate_state_value(&common("mixed"), &json!("x")).is_ok());
        assert!(validate_state_value(&common("mixed"), &json!(true)).is_ok());
        assert_eq!(
            validate_state_value(&common("mixed"), &json!({"a": 1})).severity,
            Severity::Error
        );
    }

    #[test]
    fn min_max_is_warning() {
        let c = json!({ "type": "number", "min": 0, "max": 100 });
        assert_eq!(
            validate_state_value(&c, &json!(150)).severity,
            Severity::Warn
        );
        assert_eq!(
            validate_state_value(&c, &json!(-5)).severity,
            Severity::Warn
        );
        assert!(validate_state_value(&c, &json!(50)).is_ok());
    }

    #[test]
    fn missing_type_is_warning() {
        assert_eq!(
            validate_state_value(&json!({}), &json!(1)).severity,
            Severity::Warn
        );
    }

    #[test]
    fn null_value_always_ok() {
        assert!(validate_state_value(&common("number"), &Value::Null).is_ok());
    }

    #[test]
    fn mode_from_str() {
        assert_eq!(Mode::parse("warn"), Mode::Warn);
        assert_eq!(Mode::parse("enforce"), Mode::Enforce);
        assert_eq!(Mode::parse(""), Mode::Off);
        assert_eq!(Mode::default(), Mode::Off);
    }

    #[test]
    fn validate_set_against_stored_object() {
        let s = MemStore::new();
        // Objekt-Definition: number-State
        s.set(
            b"cfg.o.javascript.0.temp",
            br#"{"type":"state","common":{"type":"number","min":0,"max":50}}"#.to_vec(),
        );
        // gueltiger SET
        let ok = validate_set(&s, b"io.javascript.0.temp", br#"{"val":21,"ack":true}"#);
        assert!(ok.unwrap().is_ok());
        // falscher Typ -> Error
        let bad = validate_set(&s, b"io.javascript.0.temp", br#"{"val":"21","ack":true}"#);
        assert_eq!(bad.unwrap().severity, Severity::Error);
        // ueber max -> Warn
        let warn = validate_set(&s, b"io.javascript.0.temp", br#"{"val":99,"ack":true}"#);
        assert_eq!(warn.unwrap().severity, Severity::Warn);
        // kein Objekt -> None (nicht anwendbar)
        assert!(validate_set(&s, b"io.unknown.0.x", br#"{"val":1}"#).is_none());
        // system/messagebox -> None
        assert!(validate_set(&s, b"io.messagebox.x", br#"{"val":1}"#).is_none());
    }
}
