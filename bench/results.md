# Speed-Test: zeroDDS-Substrat vs. Redis

Stand: 2026-06-18 · Maschine: darwin/arm64 · N(lat)=3000, N(thr)=20000, N(pub)=2000 (quick)

End-to-End über **ioredis** (derselbe Client wie ioBroker), nur Loopback, prod-safe.

| Backend | SET p50/p99 (µs) | SET kOps/s | GET p50/p99 (µs) | GET kOps/s | PUB→SUB p50/p99 (µs) |
|---|---|---|---|---|---|
| redis (docker) | 341.2 / 1.688 | 52.2 | 338.0 / 1.816 | 65.2 | 334.6 / 1.428 |
| shim-mem | 26.6 / 77.7 | 138.1 | 26.4 / 118.7 | 153.3 | 34.5 / 97.1 |
| shim-dds-live | 37.0 / 100.6 | 144.5 | 26.7 / 78.0 | 161.1 | 56.5 / 162.2 |

## Methodik & Caveats

- **redis = Baseline** (das, was wir ersetzen), **shim-mem** = reiner RESP/Shim-Overhead, **shim-dds-live** = echte zeroDDS-Daten-Plane (RTPS + TransientLocal/KeepLast-QoS).
- Latenz = sequenziell, einzeln getimt (p50/p99); Durchsatz = Pool mit fester In-Flight-Tiefe 64.
- **macOS-Caveat:** redis läuft hier via Docker Desktop; dessen VM-Netzwerk addiert ~250–300 µs. Die Redis-Zahlen sind daher **nicht** repräsentativ — für einen fairen Vergleich nativ unter Linux messen.
- Single-Node-Lauf: `shim-dds-live` nutzt den echten RTPS-Writer-Pfad, aber ohne Remote-Peer; Cross-Host-Replikationslatenz ist eine separate Messung.
- `shim-dds` (Offline) ist ein Isolations-/Smoke-Modus (kein Transport) und **kein** Durchsatz-Ziel.
