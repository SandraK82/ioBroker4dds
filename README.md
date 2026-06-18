# dds4iobroker

Ein Experiment, **ioBroker** auf **zeroDDS** zu stellen: State, Config, Messaging, Logging,
History und Identität über **ein gemeinsames Substrat** (typisierte, QoS-gesteuerte,
absicherbare DDS-Topics) statt über den Redis-/RESP-Bus. Ziel: performant, *per-Topic*
absicherbar, multi-instance, polyglott und beliebig über Hosts verteilbar — bei voller
Kompatibilität zum bestehenden Adapter-Ökosystem.

## Bericht
Die ausführliche Herleitung (ioBroker zerlegt → DDS eingeführt → Umbau Schritt für Schritt,
mit Begründungen, Code-Auszügen und Tags) gibt es zweisprachig als PDF:
- Deutsch: [`docs/report/dds4iobroker-report-de.pdf`](docs/report/dds4iobroker-report-de.pdf)
- English: [`docs/report/dds4iobroker-report-en.pdf`](docs/report/dds4iobroker-report-en.pdf)

## Aufbau
- `crates/resp-dds-server/` — backend-agnostischer RESP-Server (Drop-in-Redis) mit
  zeroDDS-Daten-Plane, Schema-Validierung, per-Topic-ACL, AEAD-Secrets, Durability.
- `packages/` — adapter-core-Transport-Hook (RESP ↔ natives DDS), HTTP-Bridge.
- `tools/adapter-report/` — datengetriebene Analyse des Adapter-Ökosystems.
- `bench/` — End-to-End-Speed-Test (siehe [`bench/README.md`](bench/README.md)).
- `test/` — Integrationstests + isoliertes Harness.

## Tests & Isolation
Alle Tests laufen isoliert: nur Loopback / ephemere Ports, eigene DDS-Domain, kein
Multicast, ephemeres `iobroker-data` pro Lauf. Ein `prod-safety`-Gate scannt Configs darauf,
dass keine Verbindung zu einem bestehenden Produktivsystem entstehen kann.

## Referenz-Upstream
`reference/js-controller` ist ein read-only Klon (nicht eingecheckt). Bei Bedarf:
```
git clone --depth 1 https://github.com/ioBroker/ioBroker.js-controller.git reference/js-controller
```

## zeroDDS
Reine-Rust-Implementierung von OMG-DDS: <https://zerodds.org> ·
Quellcode: <https://github.com/zero-objects/zero-dds>
