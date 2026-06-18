# Speed-Test / Performance-Bench

Misst **end-to-end**, was ein Adapter (über `ioredis` — denselben Client wie ioBroker)
an ioBroker-typischen Operationen erlebt, über drei Backends:

| Backend | Bedeutung |
|---|---|
| `redis (docker)` | Vanilla Redis (lokaler, ephemerer Container) — die Baseline, die wir ersetzen |
| `shim-mem` | RESP-Shim mit In-Memory-Store — reiner RESP/Shim-Overhead |
| `shim-dds-live` | RESP-Shim mit echter zeroDDS-Daten-Plane (RTPS + TransientLocal/KeepLast-QoS) |

**Operationen:** `SET io.<id>` (setState), `GET io.<id>` (getState), `PUBLISH→PSUBSCRIBE`-Round-Trip
(stateChange). **Metriken:** Latenz p50/p99/Mittel (sequenziell) + Durchsatz Ops/s (Pool fester
In-Flight-Tiefe). Watchdog-Timeout pro Messung → eine langsame Plane blockiert nie, sondern wird
als `n/a` markiert.

## Aufruf

```sh
node bench/speed-test.mjs           # voller Lauf
node bench/speed-test.mjs --quick   # kleinere N, schneller
```

Voraussetzungen: das Release-Binary mit `dds`-Feature
(`cargo build --release --features dds -p resp-dds-server`); `ioredis` (liegt unter
`test/integration/node_modules`); optional `docker` für die Redis-Baseline (sonst übersprungen).

Ausgabe: Konsolentabelle + `bench/results.json` + `bench/results.md` (drop-in für den Bericht).

## Prod-Safety

Ausschließlich `127.0.0.1` + ephemere Ports + Domain 142 + selbst gestartete Prozesse/Container.
Keine Verbindung zu externen Hosts/Redis. Vom `prod-safety`-Gate abgedeckt.

## Caveats (ehrlich)

- **macOS + Docker:** Redis läuft hier via Docker Desktop; dessen VM-Netzwerk addiert ~250–300 µs
  pro Op. Die Redis-Zahlen auf einem Mac sind daher **nicht** repräsentativ — für einen fairen
  Vergleich nativ unter **Linux** (Devserver/CI) messen.
- **Single-Node:** `shim-dds-live` nutzt den echten RTPS-Writer-Pfad, aber ohne Remote-Peer. Die
  Cross-Host-Replikationslatenz (der eigentliche DDS-Vorteil) ist eine separate Messung (TODO).
- `shim-dds` (Offline) ist ein Isolations-/Smoke-Modus ohne Transport und **kein** Durchsatz-Ziel;
  die Daten-Plane ist `dds-live`.
