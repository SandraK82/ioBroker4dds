//! ACL/Sec-Add-on (Workstream B): erzeugt aus ioBroker-Adaptern **Least-Privilege**-
//! DDS-Security-Permissions — das nachgelagerte Security-Layer, das jeder Adapter
//! erbt, ohne ihn anzufassen. Ersetzt das heutige Ehrensystem (jeder Adapter hat
//! vollen Bus-Zugriff) durch bus-erzwungene, archetyp-gerechte Grants.
//!
//! Default-Deny: ohne Grant kein Zugriff. Jeder Adapter bekommt genau seinen
//! eigenen State-/Objekt-/Messagebox-Baum + lesend `system.config`; der Archetyp
//! (aus dem Per-Adapter-Report) erweitert konservativ (Logic/Persister/Interface
//! lesen breiter). Ausgabe = OMG-DDS-Security-Permissions-XML, das
//! zerodds-security-permissions parst (`<grant>/<allow_rule>/<publish|subscribe>/<topic>`).
//!
//! Wirksam nur ab SecurityProfile::Governed (siehe [`crate::acl::SecurityProfile`]);
//! in off/lan-trust sind die Grants deklariert, aber nicht erzwungen (Hobby-Reibung null).

/// Ein Least-Privilege-Grant für eine Adapter-Instanz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterGrant {
    pub subject: String, // X.509-CN der Adapter-Identität
    pub publish: Vec<String>,
    pub subscribe: Vec<String>,
}

/// Leitet das Default-Grant aus Adaptername, Instanz und Archetyp ab.
/// `archetype` z. B. "A-Producer".."E-Manager" (aus dem Report).
pub fn default_grant(adapter: &str, instance: u32, archetype: &str) -> AdapterGrant {
    let own_states = format!("io.{adapter}.{instance}.*");
    let own_objects = format!("io.objects.{adapter}.{instance}.*");
    let own_mbox = format!("messagebox.{adapter}.{instance}.*");

    // Basis: eigener State-/Objekt-Baum (rw) + eigene Messagebox (rw) + system.config (r).
    let publish = vec![own_states.clone(), own_objects.clone(), own_mbox.clone()];
    let mut subscribe = vec![
        own_states.clone(),
        own_mbox.clone(),
        "system.config".to_string(),
    ];

    // Archetyp-Erweiterung (konservativ, aus dem Report abgeleitet):
    match archetype.chars().next() {
        // B-Logic / C-Persister / D-Interface: reagieren auf / persistieren / servieren
        // viele States -> breiter LESE-Zugriff, aber Schreiben bleibt auf eigenem Baum.
        Some('B') | Some('C') | Some('D') => {
            subscribe.push("io.*".to_string());
        }
        // E-Manager: Verwaltung -> liest system.* (read-only), schreibt weiter nur eigenen Baum.
        Some('E') => {
            subscribe.push("io.*".to_string());
            subscribe.push("system.*".to_string());
        }
        // A-Producer (default): nur eigener Baum. Konkrete Fremd-Reads kommen additiv
        // aus der Code-Analyse (iob-security-Generator), nie als Wildcard.
        _ => {}
    }

    AdapterGrant {
        subject: format!("CN=iob.{adapter}.{instance}"),
        publish,
        subscribe,
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn topics_block(tag: &str, topics: &[String]) -> String {
    if topics.is_empty() {
        return String::new();
    }
    let inner: String = topics
        .iter()
        .map(|t| format!("<topic>{}</topic>", xml_escape(t)))
        .collect();
    format!("      <{tag}>{inner}</{tag}>\n")
}

/// Serialisiert Grants als OMG-DDS-Security-Permissions-XML (unsigniert;
/// Signatur ist der separate PKI-Schritt).
pub fn to_permissions_xml(grants: &[AdapterGrant]) -> String {
    let mut out = String::from("<permissions>\n");
    for g in grants {
        out.push_str("  <grant><subject_name>");
        out.push_str(&xml_escape(&g.subject));
        out.push_str("</subject_name>\n    <allow_rule>\n");
        out.push_str(&topics_block("publish", &g.publish));
        out.push_str(&topics_block("subscribe", &g.subscribe));
        out.push_str("    </allow_rule>\n  </grant>\n");
    }
    out.push_str("</permissions>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn producer_grant_is_own_tree_only() {
        let g = default_grant("hm-rpc", 0, "A-Producer");
        assert_eq!(g.subject, "CN=iob.hm-rpc.0");
        assert!(g.publish.contains(&"io.hm-rpc.0.*".to_string()));
        assert!(g.publish.contains(&"io.objects.hm-rpc.0.*".to_string()));
        assert!(g.subscribe.contains(&"system.config".to_string()));
        // KEIN breiter Bus-Zugriff für Producer
        assert!(!g.subscribe.contains(&"io.*".to_string()));
        // niemals system.user.* / secrets
        assert!(!g.publish.iter().any(|t| t.contains("system.user")));
    }

    #[test]
    fn logic_gets_broad_read_not_write() {
        let g = default_grant("javascript", 0, "B-Logic");
        assert!(g.subscribe.contains(&"io.*".to_string())); // breiter LESE-Zugriff
                                                            // Schreiben bleibt eigener Baum
        assert!(g.publish.contains(&"io.javascript.0.*".to_string()));
        assert!(!g.publish.contains(&"io.*".to_string()));
    }

    #[test]
    fn manager_reads_system_but_writes_own() {
        let g = default_grant("admin", 0, "E-Manager");
        assert!(g.subscribe.contains(&"system.*".to_string()));
        assert!(!g.publish.contains(&"system.*".to_string()));
    }

    #[test]
    fn permissions_xml_well_formed() {
        let grants = vec![default_grant("hm-rpc", 0, "A-Producer")];
        let xml = to_permissions_xml(&grants);
        assert!(xml.starts_with("<permissions>"));
        assert!(xml.contains("<subject_name>CN=iob.hm-rpc.0</subject_name>"));
        assert!(xml.contains("<publish><topic>io.hm-rpc.0.*</topic>"));
        assert!(xml.contains("<subscribe>"));
        assert!(xml.trim_end().ends_with("</permissions>"));
        // ausgewogene Tags
        assert_eq!(
            xml.matches("<grant>").count(),
            xml.matches("</grant>").count()
        );
    }

    #[test]
    fn xml_escapes_special_chars() {
        let g = AdapterGrant {
            subject: "CN=a&b".into(),
            publish: vec!["io.x<>".into()],
            subscribe: vec![],
        };
        let xml = to_permissions_xml(&[g]);
        assert!(xml.contains("CN=a&amp;b"));
        assert!(xml.contains("io.x&lt;&gt;"));
    }
}
