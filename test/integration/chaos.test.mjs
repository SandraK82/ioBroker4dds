// Chaos/Resilienz (Phase 7, Cutover-Kernbeweis): kein Single-Point-of-Failure.
// Beim Redis-Multihost-Bus killt der Broker-Ausfall alles. Bei zeroDDS-P2P
// überlebt ein Knoten-Ausfall: verbleibende Instanzen laufen weiter, ein neuer
// Knoten bekommt den Stand der Überlebenden. Braucht dds-live (sonst Skip).
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const opt = port => ({ host: '127.0.0.1', port, maxRetriesPerRequest: 1, retryStrategy: () => null, lazyConnect: true });

function live(port) {
    return spawn(bin, [], { env: { ...process.env, RESP_BIND: `127.0.0.1:${port}`, RESP_BACKEND: 'dds-live', DDS_DOMAIN_ID: '142' }, stdio: 'ignore' });
}
async function up(port) {
    const c = new Redis(opt(port));
    try { await c.connect(); await c.ping(); c.disconnect(); return true; } catch { c.disconnect(); return false; }
}
async function until(fn, ms = 6000) {
    const end = Date.now() + ms;
    while (Date.now() < end) { const v = await fn(); if (v) return v; await sleep(50); }
    return null;
}

let a, b, c, available = false;

before(async () => {
    a = live(63851);
    b = live(63852);
    await sleep(1200);
    available = (await up(63851)) && (await up(63852));
    if (!available) console.error('SKIP chaos: dds-live nicht verfügbar (mem-Build?)');
});

after(() => { a?.kill('SIGKILL'); b?.kill('SIGKILL'); c?.kill('SIGKILL'); });

test('Knoten-Ausfall: Überlebende laufen weiter, neuer Knoten bekommt Stand', async t => {
    if (!available) return t.skip('dds-live nicht verfügbar');
    const ra = new Redis(opt(63851)); await ra.connect();
    const rb = new Redis(opt(63852)); await rb.connect();

    // A schreibt; B repliziert.
    const rep = await until(async () => {
        await ra.set('io.chaos.k', JSON.stringify({ val: 1 }));
        return rb.get('io.chaos.k');
    });
    assert.ok(rep, 'B muss A-State repliziert haben');

    // A fällt aus (SIGKILL = harter Ausfall).
    ra.disconnect();
    a.kill('SIGKILL');
    a = null;
    await sleep(500);

    // B lebt weiter: liefert den Stand und akzeptiert neue Writes.
    assert.ok(await rb.get('io.chaos.k'), 'B muss nach A-Ausfall weiter funktionieren');
    await rb.set('io.chaos.k2', JSON.stringify({ val: 2 }));

    // Neuer Knoten C joint -> bekommt den von B (Überlebender) geschriebenen Stand.
    c = live(63853);
    await sleep(1200);
    const rc = new Redis(opt(63853)); await rc.connect();
    const got = await until(async () => {
        await rb.set('io.chaos.k2', JSON.stringify({ val: 2 })); // B re-publisht bis C matched
        return rc.get('io.chaos.k2');
    });
    assert.ok(got, 'neuer Knoten C muss den Stand des Überlebenden B bekommen');
    assert.equal(JSON.parse(got).val, 2);
    ra.disconnect(); rb.disconnect(); rc.disconnect();
});
