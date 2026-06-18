# crates/ — Rust-Komponenten

zeroDDS-Anbindung, RESP-Server und Bridges. Wird in den Phasen befüllt:

- `resp-dds-server/` — **Phase 0**: RESP-Protokoll-Server auf zeroDDS (Keystone)
- `iob-topics/` — **Phase 2**: Key/Topic-Mapping + XTypes-Schema-Registry
- `iob-durability/` — **Phase 5**: History/Lake-Anbindung (TieredStore)
- `iob-security/` — **Phase 4**: Governance/Permissions-XML-Generator aus ioBroker-ACL

Hintergrund und Herleitung: siehe [Bericht](../docs/report/) (`docs/report/`).
