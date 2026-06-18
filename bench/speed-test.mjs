// speed-test.mjs — End-to-End-Performance des Substrats, wie ein Adapter (ioredis)
// es erlebt. Vergleicht drei Backends auf ioBroker-typischen Operationen:
//   * redis     — Vanilla Redis (docker, loopback, ephemer) = was wir ersetzen
//   * shim-mem  — RESP-Shim in-memory          = reiner RESP/Shim-Overhead
//   * shim-dds  — RESP-Shim mit zeroDDS-Storage = Kosten der Substrat-Plane
// Operationen: SET (setState), GET (getState), PUB->SUB-Round-Trip (stateChange).
// Metriken: Latenz p50/p99/Mittel (sequenziell) + Durchsatz Ops/s (nebenläufig).
//
// PROD-SAFETY: ausschließlich 127.0.0.1 + ephemere Ports + Domain 142 + selbst
// gestartete Prozesse/Container. KEINE Verbindung zu externen Hosts/Redis.
//
// Aufruf:  node bench/speed-test.mjs           (alle verfügbaren Backends)
//          node bench/speed-test.mjs --quick   (kleinere N, schneller)

import { spawn, spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { writeFileSync } from 'node:fs';
import net from 'node:net';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
// ioredis liegt im Integrations-Test-Setup (gleicher Client wie ioBroker).
const require = createRequire(join(root, 'test', 'integration', 'package.json'));
const Redis = require('ioredis');

const BIN = join(root, 'target', 'release', 'resp-dds-server');
const QUICK = process.argv.includes('--quick');
const N = {
    warmup: QUICK ? 500 : 2000,
    lat: QUICK ? 3000 : 10000, // sequenzielle, einzeln getimte Ops
    thr: QUICK ? 20000 : 50000, // nebenläufige Ops für Durchsatz
    pub: QUICK ? 2000 : 5000, // Pub/Sub-Round-Trips
};
const DOMAIN = '142';
// repräsentativer ioBroker-State (~80 B)
const VAL = JSON.stringify({ val: true, ack: true, ts: 1_750_000_000_000, q: 0, from: 'system.adapter.bench.0' });

const sleep = ms => new Promise(r => setTimeout(r, ms));

function freePort() {
    return new Promise((res, rej) => {
        const s = net.createServer();
        s.listen(0, '127.0.0.1', () => {
            const p = s.address().port;
            s.close(() => res(p));
        });
        s.on('error', rej);
    });
}

function pct(sorted, p) {
    if (!sorted.length) return 0;
    const i = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
    return sorted[i];
}

async function connect(port) {
    const r = new Redis({ host: '127.0.0.1', port, maxRetriesPerRequest: 2, lazyConnect: true });
    for (let i = 0; i < 100; i++) {
        try {
            await r.connect();
            await r.ping();
            return r;
        } catch {
            await sleep(100);
        }
    }
    throw new Error(`konnte nicht zu 127.0.0.1:${port} verbinden`);
}

// --- Backend-Starter ----------------------------------------------------------
async function startShim(backend) {
    const port = await freePort();
    const env = { ...process.env, RESP_BIND: `127.0.0.1:${port}`, DDS_DOMAIN_ID: DOMAIN };
    if (backend && backend !== 'mem') env.RESP_BACKEND = backend; // 'dds' | 'dds-live'
    const proc = spawn(BIN, [], { env, stdio: 'ignore' });
    await sleep(600);
    return { port, stop: () => proc.kill('SIGKILL') };
}

function dockerAvailable() {
    const r = spawnSync('docker', ['info'], { stdio: 'ignore' });
    return r.status === 0;
}

async function startRedisDocker() {
    const port = await freePort();
    const name = `iob-bench-redis-${port}`;
    const run = spawnSync('docker', ['run', '-d', '--rm', '--name', name,
        '-p', `127.0.0.1:${port}:6379`, 'redis:7-alpine'], { encoding: 'utf8' });
    if (run.status !== 0) throw new Error('docker redis start fehlgeschlagen: ' + (run.stderr || '').trim());
    return { port, stop: () => spawnSync('docker', ['rm', '-f', name], { stdio: 'ignore' }) };
}

// --- Messungen ----------------------------------------------------------------
async function measureLatency(r, op) {
    const lat = new Float64Array(N.lat);
    for (let i = 0; i < N.lat; i++) {
        const k = `io.bench.${i & 1023}`;
        const t = process.hrtime.bigint();
        if (op === 'set') await r.set(k, VAL);
        else await r.get(k);
        lat[i] = Number(process.hrtime.bigint() - t) / 1000; // µs
    }
    const s = Array.from(lat).sort((a, b) => a - b);
    const mean = s.reduce((a, b) => a + b, 0) / s.length;
    return { p50: pct(s, 50), p99: pct(s, 99), mean };
}

// Durchsatz über einen Pool mit FESTER In-Flight-Tiefe (realistischer als ein
// 1000er-Burst; verhindert, dass eine langsame Plane unter Überlast wegkippt).
const POOL = 64;
async function measureThroughput(r, op) {
    if (op === 'get') for (let i = 0; i < 1024; i++) await r.set(`io.bench.${i}`, VAL);
    const t = process.hrtime.bigint();
    let issued = 0;
    const one = () => {
        const k = `io.bench.${issued++ & 1023}`;
        return op === 'set' ? r.set(k, VAL) : r.get(k);
    };
    async function worker() { while (issued < N.thr) await one(); }
    await Promise.all(Array.from({ length: POOL }, worker));
    const sec = Number(process.hrtime.bigint() - t) / 1e9;
    return Math.round(N.thr / sec);
}

// Watchdog: eine Messung darf nie hängen — bei Timeout -> null (= n/a im Report).
function withTimeout(promise, ms, label) {
    let to;
    const guard = new Promise((_, rej) => { to = setTimeout(() => rej(new Error(`timeout ${label}`)), ms); });
    return Promise.race([promise.finally(() => clearTimeout(to)), guard]);
}
const MEAS_TIMEOUT = QUICK ? 20000 : 45000;

async function measurePubSub(port) {
    const sub = await connect(port);
    const pub = await connect(port);
    const pending = new Map();
    sub.on('pmessage', (_pat, _ch, msg) => {
        const p = pending.get(msg);
        if (p) {
            p(Number(process.hrtime.bigint()));
            pending.delete(msg);
        }
    });
    await sub.psubscribe('io.bench.*');
    await sleep(100);
    const lat = [];
    for (let i = 0; i < N.pub; i++) {
        const token = `m${i}`;
        const t0 = process.hrtime.bigint();
        const got = new Promise(res => pending.set(token, res));
        await pub.publish(`io.bench.ch`, token);
        const t1 = await got;
        lat.push((t1 - Number(t0)) / 1000); // µs
    }
    sub.disconnect();
    pub.disconnect();
    const s = lat.sort((a, b) => a - b);
    return { p50: pct(s, 50), p99: pct(s, 99), mean: s.reduce((a, b) => a + b, 0) / s.length };
}

async function warmup(r) {
    for (let i = 0; i < N.warmup; i++) await r.set(`io.bench.${i & 255}`, VAL);
}

async function runBackend(label, start) {
    process.stdout.write(`\n[${label}] starte … `);
    const be = await start();
    try {
        const r = await connect(be.port);
        const safe = (p, label) => withTimeout(p, MEAS_TIMEOUT, label).catch(e => {
            process.stdout.write(`[${e.message}] `);
            return null;
        });
        process.stdout.write('warmup … ');
        await warmup(r);
        process.stdout.write('SET … ');
        const setLat = await safe(measureLatency(r, 'set'), 'set-lat');
        const setThr = await safe(measureThroughput(r, 'set'), 'set-thr');
        process.stdout.write('GET … ');
        const getLat = await safe(measureLatency(r, 'get'), 'get-lat');
        const getThr = await safe(measureThroughput(r, 'get'), 'get-thr');
        process.stdout.write('PUB/SUB … ');
        const ps = await safe(measurePubSub(be.port), 'pubsub');
        r.disconnect();
        process.stdout.write('fertig.\n');
        return { label, setLat, setThr, getLat, getThr, pubsub: ps };
    } finally {
        be.stop();
        await sleep(300);
    }
}

// Cross-Host-Latenz: zwei dds-live-Instanzen (gleiche Domain), PUBLISH@A ->
// Empfang@B über DDS. Das ist der DDS-Eigenvorteil, den ein Redis broker-frei
// nicht hat. Misst die Notify-Replikationslatenz A->B.
async function runCrossHost() {
    process.stdout.write(`\n[cross-host A->B (dds-live)] starte … `);
    const a = await startShim('dds-live');
    const b = await startShim('dds-live');
    try {
        const pub = await connect(a.port);
        const sub = await connect(b.port);
        const pending = new Map();
        sub.on('pmessage', (_p, _c, msg) => { const r = pending.get(msg); if (r) { r(Number(process.hrtime.bigint())); pending.delete(msg); } });
        await sub.psubscribe('io.bench.*');
        await sleep(800); // SPDP/SEDP-Matching abwarten
        const lat = [];
        for (let i = 0; i < N.pub; i++) {
            const token = `x${i}`;
            const t0 = process.hrtime.bigint();
            const got = new Promise(res => pending.set(token, res));
            await pub.publish('io.bench.ch', token);
            const winner = await Promise.race([got, sleep(2000).then(() => null)]);
            if (winner) lat.push((winner - Number(t0)) / 1000);
        }
        pub.disconnect(); sub.disconnect();
        process.stdout.write(`fertig (${lat.length}/${N.pub} zugestellt).\n`);
        if (!lat.length) return { label: 'cross-host A->B (dds-live)', setLat: null, setThr: null, getLat: null, getThr: null, pubsub: null };
        const s = lat.sort((x, y) => x - y);
        return { label: 'cross-host A->B (dds-live)', setLat: null, setThr: null, getLat: null, getThr: null,
            pubsub: { p50: pct(s, 50), p99: pct(s, 99), mean: s.reduce((x, y) => x + y, 0) / s.length } };
    } finally { a.stop(); b.stop(); await sleep(300); }
}

// --- Ausgabe ------------------------------------------------------------------
function fmt(n) { return n >= 1000 ? Math.round(n).toLocaleString('de-DE') : n.toFixed(1); }
function lat(x) { return x ? `${fmt(x.p50)} / ${fmt(x.p99)}` : 'n/a'; }
function thr(x) { return x ? (x / 1000).toFixed(1) : 'n/a'; }

function table(results) {
    const rows = [];
    rows.push(['Backend', 'SET p50/p99 µs', 'SET kOps/s', 'GET p50/p99 µs', 'GET kOps/s', 'PUB→SUB p50/p99 µs']);
    for (const r of results) {
        rows.push([r.label, lat(r.setLat), thr(r.setThr), lat(r.getLat), thr(r.getThr), lat(r.pubsub)]);
    }
    const w = rows[0].map((_, c) => Math.max(...rows.map(r => r[c].length)));
    return rows.map((r, i) =>
        r.map((c, j) => c.padEnd(w[j])).join('  |  ') + (i === 0 ? '\n' + w.map(x => '-'.repeat(x)).join('--+--') : '')
    ).join('\n');
}

function markdown(results, meta) {
    let md = `# Speed-Test: zeroDDS-Substrat vs. Redis\n\n`;
    md += `Stand: ${meta.date} · Maschine: ${meta.platform} · N(lat)=${N.lat}, N(thr)=${N.thr}, N(pub)=${N.pub}` +
        `${QUICK ? ' (quick)' : ''}\n\n`;
    md += `End-to-End über **ioredis** (derselbe Client wie ioBroker), nur Loopback, prod-safe.\n\n`;
    md += `| Backend | SET p50/p99 (µs) | SET kOps/s | GET p50/p99 (µs) | GET kOps/s | PUB→SUB p50/p99 (µs) |\n`;
    md += `|---|---|---|---|---|---|\n`;
    for (const r of results) {
        md += `| ${r.label} | ${lat(r.setLat)} | ${thr(r.setThr)} | ${lat(r.getLat)} | ${thr(r.getThr)} | ${lat(r.pubsub)} |\n`;
    }
    md += `\n## Methodik & Caveats\n\n`;
    md += `- **redis = Baseline** (das, was wir ersetzen), **shim-mem** = reiner RESP/Shim-Overhead, `;
    md += `**shim-dds-live** = echte zeroDDS-Daten-Plane (RTPS + TransientLocal/KeepLast-QoS).\n`;
    md += `- Latenz = sequenziell, einzeln getimt (p50/p99); Durchsatz = Pool mit fester In-Flight-Tiefe ${POOL}.\n`;
    md += `- **macOS-Caveat:** redis läuft hier via Docker Desktop; dessen VM-Netzwerk addiert ~250–300 µs. `;
    md += `Die Redis-Zahlen sind daher **nicht** repräsentativ — für einen fairen Vergleich nativ unter Linux messen.\n`;
    md += `- Single-Node-Lauf: \`shim-dds-live\` nutzt den echten RTPS-Writer-Pfad, aber ohne Remote-Peer; `;
    md += `Cross-Host-Replikationslatenz ist eine separate Messung.\n`;
    md += `- \`shim-dds\` (Offline) ist ein Isolations-/Smoke-Modus (kein Transport) und **kein** Durchsatz-Ziel.\n`;
    if (!meta.redis) md += `- Vanilla-Redis-Baseline übersprungen (docker/redis nicht verfügbar).\n`;
    return md;
}

// --- Hauptlauf ----------------------------------------------------------------
const results = [];
let redisAvailable = false;
try {
    if (dockerAvailable()) {
        redisAvailable = true;
        results.push(await runBackend('redis (docker)', startRedisDocker));
    } else {
        console.log('\n[redis] docker nicht verfügbar — Baseline übersprungen.');
    }
} catch (e) {
    console.log(`\n[redis] übersprungen: ${e.message}`);
}
results.push(await runBackend('shim-mem', () => startShim('mem')));
// dds-live = die echte RTPS/QoS-Daten-Plane (Offline ist nur Isolations-Smoke).
results.push(await runBackend('shim-dds-live', () => startShim('dds-live')));
// Cross-Host-Replikationslatenz (zwei Instanzen über DDS).
results.push(await runCrossHost());

console.log('\n' + table(results) + '\n');

const meta = { date: new Date().toISOString().slice(0, 10), platform: `${process.platform}/${process.arch}`, redis: redisAvailable };
writeFileSync(join(here, 'results.json'), JSON.stringify({ meta, N, results }, null, 2));
writeFileSync(join(here, 'results.md'), markdown(results, meta));
console.log(`geschrieben: bench/results.json, bench/results.md`);
process.exit(0);
