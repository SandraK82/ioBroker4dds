// P5/P6: RESP-Shim als erzwingendes, PER-TOPIC-ACL-Gateway (RESP_SECURITY=governed).
// Die Policy gehoert zum Datum: das OBJEKT traegt seine eigene acl (owner/group/bits).
// Dieselbe Topic-ACL entscheidet je Identitaet — NICHT per-Adapter-Einstellung.
// ioredis sendet `password` als AUTH <user> -> Principal (Gruppen aus system.group.*).
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63921;
let server;
const conn = extra => new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 1, retryStrategy: () => null, ...extra });

before(async () => {
    server = spawn(bin, [], { env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142', RESP_SECURITY: 'governed' }, stdio: 'ignore' });
    await sleep(500);
    // Admin seedet: ein Objekt mit EIGENER acl (owner=alice, group=users; 0x664 = owner rw,
    // group rw, others r) + die Gruppe users mit Mitglied carol.
    const admin = conn({ password: 'system.user.admin' });
    await admin.set('cfg.o.light.0.state', JSON.stringify({ type: 'state', common: { type: 'boolean' }, acl: { owner: 'system.user.alice', ownerGroup: 'system.group.users', object: 0x664, state: 0x664 } }));
    await admin.set('cfg.o.system.group.users', JSON.stringify({ type: 'group', common: { name: 'Users', members: ['system.user.carol'] } }));
    admin.disconnect();
});
after(() => server?.kill('SIGTERM'));

test('ohne AUTH: NOAUTH', async () => {
    const r = conn({});
    await assert.rejects(() => r.get('io.light.0.state'), /NOAUTH|Authentication/);
    r.disconnect();
});

test('per-Topic: owner (alice) darf schreiben', async () => {
    const r = conn({ password: 'system.user.alice' });
    assert.equal(await r.set('io.light.0.state', JSON.stringify({ val: true, ack: true })), 'OK');
    r.disconnect();
});

test('per-Topic: Fremder (bob) darf lesen, NICHT schreiben — am selben Topic', async () => {
    const r = conn({ password: 'system.user.bob' });
    assert.ok(await r.get('io.light.0.state')); // others: read erlaubt
    await assert.rejects(() => r.set('io.light.0.state', JSON.stringify({ val: false })), /NOPERM|permission/);
    r.disconnect();
});

test('per-Topic: Gruppenmitglied (carol) darf schreiben (group rw)', async () => {
    const r = conn({ password: 'system.user.carol' }); // Mitglied von system.group.users
    assert.equal(await r.set('io.light.0.state', JSON.stringify({ val: true, ack: true })), 'OK');
    r.disconnect();
});
