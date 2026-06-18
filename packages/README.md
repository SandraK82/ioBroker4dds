# packages/ — TypeScript-Komponenten

Glue zwischen ioBrokers TS-Welt und Rust-DDS (`zerodds-ts-node`, NAPI-RS).

- `adapter-core-dds/` — adapter-core mit nativem DDS-Pfad + Capability-Flag (`legacy` | `native-dds-aware`)
- `db-states-dds/` — **Phase 1**: nativer States-DB-Client
- `db-objects-dds/` — **Phase 2**: nativer Objects-DB-Client

Hintergrund und Herleitung: siehe [Bericht](../docs/report/) (`docs/report/`).
