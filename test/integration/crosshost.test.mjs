// Cross-Host-Integrationstest: zwei dds-live-Shim-Prozesse auf Domain 142.
// Beweist über zeroDDS (ohne Redis): State-Replikation, stateChange-Pub/Sub,
// und sendTo/messagebox — jeweils von Instanz A nach Instanz B.
//
// Braucht den dds-Build (RESP_BACKEND=dds-live). Ohne dds-Unterstützung im Binary
// werden die Tests übersprungen (Skip), damit der mem-Lauf grün bleibt.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PA = 63821;
const PB = 63822;
const opt = port => ({ host: '127.0.0.1', port, maxRetriesPerRequest: 1, retryStrategy: () => null, lazyConnect: true });

let srvA, srvB, available = false;

function spawnLive(port) {
    return spawn(bin, [], {
        env: { ...process.env, RESP_BIND: `127.0.0.1:${port}`, RESP_BACKEND: 'dds-live', DDS_DOMAIN_ID: '142' },
        stdio: 'ignore',
    });
}

async function canConnect(port) {
    const c = new Redis(opt(port));
    try {
        await c.connect();
        await c.ping();
        c.disconnect();
        return true;
    } catch {
        c.disconnect();
        return false;
    }
}

before(async () => {
    srvA = spawnLive(PA);
    srvB = spawnLive(PB);
    await sleep(1200);
    available = (await canConnect(PA)) && (await canConnect(PB));
    if (!available) console.error('SKIP crosshost: dds-live-Binary nicht verfügbar (mem-Build?)');
});

after(() => {
    srvA?.kill('SIGTERM');
    srvB?.kill('SIGTERM');
});

// Schreibt wiederholt auf A und prüft B, bis Wert da ist oder Timeout.
async function replicates(write, read, ms = 6000) {
    const deadline = Date.now() + ms;
    while (Date.now() < deadline) {
        await write();
        const v = await read();
        if (v) return v;
        await sleep(50);
    }
    return null;
}

test('State-Replikation A→B (kein Redis)', async t => {
    if (!available) return t.skip('dds-live nicht verfügbar');
    const a = new Redis(opt(PA)); await a.connect();
    const b = new Redis(opt(PB)); await b.connect();
    const got = await replicates(
        () => a.set('io.crosshost.s', JSON.stringify({ val: 5, ack: true })),
        () => b.get('io.crosshost.s'),
    );
    a.disconnect(); b.disconnect();
    assert.equal(got, '{"val":5,"ack":true}');
});

test('stateChange-Pub/Sub A→B (pmessage)', async t => {
    if (!available) return t.skip('dds-live nicht verfügbar');
    const subB = new Redis(opt(PB)); await subB.connect();
    const pubA = new Redis(opt(PA)); await pubA.connect();
    let ev = null;
    subB.on('pmessage', (p, c, m) => { if (!ev) ev = { p, c, m }; });
    await subB.psubscribe('io.system.adapter.*');
    await sleep(300);
    const got = await replicates(
        () => pubA.publish('io.system.adapter.x.0.alive', '{"val":true}'),
        async () => ev,
    );
    subB.disconnect(); pubA.disconnect();
    assert.ok(got, 'pmessage muss ankommen');
    assert.equal(got.c, 'io.system.adapter.x.0.alive');
});

test('sendTo/messagebox A→B (message)', async t => {
    if (!available) return t.skip('dds-live nicht verfügbar');
    const subB = new Redis(opt(PB)); await subB.connect();
    const pubA = new Redis(opt(PA)); await pubA.connect();
    const channel = 'messagebox.system.adapter.javascript.0';
    let msg = null;
    subB.on('message', (c, m) => { if (!msg) msg = { c, m }; });
    await subB.subscribe(channel);
    await sleep(300);
    const payload = JSON.stringify({ command: 'toScript', message: 'hi', from: 'A' });
    const got = await replicates(
        () => pubA.publish(channel, payload),
        async () => msg,
    );
    subB.disconnect(); pubA.disconnect();
    assert.ok(got, 'messagebox-Nachricht muss cross-host ankommen (sendTo)');
    assert.equal(got.c, channel);
    assert.equal(got.m, payload);
});
