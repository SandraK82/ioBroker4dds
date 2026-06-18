# Speed-Test: zeroDDS-Substrat vs. Redis

Stand: 2026-06-18 · Maschine: darwin/arm64 · N(lat)=3000, N(thr)=20000, N(pub)=2000 (quick)

End-to-End über **ioredis** (derselbe Client wie ioBroker), nur Loopback, prod-safe.

| Backend | SET p50/p99 (µs) | SET kOps/s | GET p50/p99 (µs) | GET kOps/s | PUB→SUB p50/p99 (µs) |
|---|---|---|---|---|---|
| redis (docker) | 276.1 / 1.446 | 55.9 | 276.3 / 1.384 | 51.4 | 328.6 / 1.448 |
| shim-mem | 27.6 / 107.1 | 105.7 | 25.1 / 79.0 | 154.5 | 37.8 / 103.6 |
| shim-dds-live | 39.5 / 117.5 | 142.0 | 29.6 / 105.5 | 147.8 | 49.0 / 146.5 |
| cross-host A->B (dds-live) | n/a | n/a | n/a | n/a | 23.372 / 46.740 |

## Methodik & Caveats

- **redis = Baseline** (das, was wir ersetzen), **shim-mem** = reiner RESP/Shim-Overhead, **shim-dds-live** = echte zeroDDS-Daten-Plane (RTPS + TransientLocal/KeepLast-QoS).
- Latenz = sequenziell, einzeln getimt (p50/p99); Durchsatz = Pool mit fester In-Flight-Tiefe 64.
- **macOS-Caveat:** redis läuft hier via Docker Desktop; dessen VM-Netzwerk addiert ~250–300 µs. Die Redis-Zahlen sind daher **nicht** repräsentativ — für einen fairen Vergleich nativ unter Linux messen.
- Single-Node-Lauf: `shim-dds-live` nutzt den echten RTPS-Writer-Pfad, aber ohne Remote-Peer; Cross-Host-Replikationslatenz ist eine separate Messung.
- `shim-dds` (Offline) ist ein Isolations-/Smoke-Modus (kein Transport) und **kein** Durchsatz-Ziel.
