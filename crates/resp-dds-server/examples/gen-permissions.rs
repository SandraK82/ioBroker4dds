//! Erzeugt aus dem Per-Adapter-Report-Dataset (tools/adapter-report/dataset.json)
//! die ökosystemweiten Least-Privilege-DDS-Security-Permissions — das ACL/Sec-Add-on
//! angewandt auf die GANZE Adaptermenge.
//!
//!   cargo run --example gen-permissions -- tools/adapter-report/dataset.json > permissions-all.xml

use resp_dds_server::iob_security::{default_grant, to_permissions_xml, AdapterGrant};

fn main() {
    let path = std::env::args().nth(1).expect("Pfad zu dataset.json");
    let raw = std::fs::read_to_string(&path).expect("dataset.json lesbar");
    let data: serde_json::Value = serde_json::from_str(&raw).expect("dataset.json JSON");
    let arr = data.as_array().expect("dataset.json = Array");

    let grants: Vec<AdapterGrant> = arr
        .iter()
        .filter_map(|e| {
            let name = e.get("name")?.as_str()?;
            if e.get("error").is_some() {
                return None;
            }
            let arch = e
                .get("archetype")
                .and_then(|a| a.as_str())
                .unwrap_or("A-Producer");
            Some(default_grant(name, 0, arch))
        })
        .collect();

    eprintln!("Permissions für {} Adapter generiert", grants.len());
    print!("{}", to_permissions_xml(&grants));
}
