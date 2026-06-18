// Integrationstest: ioBrokers echter Redis-Client (ioredis) gegen den RESP-Shim.
// Beweist Wire-Treue auf Bibliotheksebene (Connect-Handshake, RESP-Parsing,
// Pipelining, scanStream, Pub/Sub, SCRIPT/EVALSHA).
//
// Prod-sicher: Shim bindet 127.0.0.1:63794, Domain 142, kein Netz/Multicast.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63794;
let server;

function connect() {
    return new Redis({ host: '127.0.0.1', port: PORT, lazyConnect: false, maxRetriesPerRequest: 2 });
}

before(async () => {
    server = spawn(bin, [], {
        env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' },
        stdio: 'ignore',
    });
    await sleep(500); // Server hochfahren lassen
});

after(() => {
    server?.kill('SIGTERM');
});

test('connect + ping', async () => {
    const r = connect();
    assert.equal(await r.ping(), 'PONG');
    r.disconnect();
});

test('set/get/mget (States-Storage)', async () => {
    const r = connect();
    await r.set('io.test.s1', JSON.stringify({ val: 21.5, ack: true }));
    assert.equal(await r.get('io.test.s1'), '{"val":21.5,"ack":true}');
    await r.set('io.test.s2', 'x');
    assert.deepEqual(await r.mget('io.test.s1', 'missing', 'io.test.s2'), [
        '{"val":21.5,"ack":true}',
        null,
        'x',
    ]);
    r.disconnect();
});

test('scanStream (genutzt von _getKeysViaScan)', async () => {
    const r = connect();
    await r.set('io.scan.a', '1');
    await r.set('io.scan.b', '1');
    await r.set('other.scan.c', '1');
    const found = [];
    await new Promise((resolve, reject) => {
        const stream = r.scanStream({ match: 'io.scan.*', count: 250 });
        stream.on('data', keys => found.push(...keys));
        stream.on('end', resolve);
        stream.on('error', reject);
    });
    assert.deepEqual(found.sort(), ['io.scan.a', 'io.scan.b']);
    r.disconnect();
});

test('pub/sub: psubscribe empfaengt pmessage (stateChange-Flow)', async () => {
    const sub = connect();
    const pub = connect();
    const got = new Promise(resolve => {
        sub.on('pmessage', (pattern, channel, message) => resolve({ pattern, channel, message }));
    });
    await sub.psubscribe('io.system.adapter.*');
    await sleep(100);
    await pub.publish('io.system.adapter.hm-rpc.0.alive', '{"val":true}');
    const ev = await got;
    assert.equal(ev.pattern, 'io.system.adapter.*');
    assert.equal(ev.channel, 'io.system.adapter.hm-rpc.0.alive');
    assert.equal(ev.message, '{"val":true}');
    sub.disconnect();
    pub.disconnect();
});

test('SCRIPT LOAD + EVALSHA filter-View (getObjectView)', async () => {
    const r = connect();
    // ioBroker laedt die Lua-Skripte und ruft sie per evalsha; wir simulieren den
    // filter-View (numkeys=6) wie objectsInRedisClient.ts.
    const filterLua = '-- func filter\nlocal r = redis.call("SCAN", c)\ncjson.decode(o)';
    const sha = await r.script('LOAD', filterLua);
    assert.match(sha, /^[0-9a-f]{40}$/);

    await r.set('cfg.o.alpha', JSON.stringify({ type: 'state', common: {} }));
    await r.set('cfg.o.beta', JSON.stringify({ type: 'device' }));
    await r.set('cfg.o.gamma', JSON.stringify({ type: 'state' }));

    // evalsha(sha, 6, objNs, startkey, endkey, type, cursor, setns)
    const res = await r.evalsha(sha, 6, 'cfg.o.', '', '香', 'state', '0', 'meta.sets.object.type.state');
    // Ergebnis: [[obj-json...], cursor]
    assert.ok(Array.isArray(res), 'Array erwartet');
    assert.equal(res[1], '0', 'Cursor 0');
    const rows = res[0];
    assert.equal(rows.length, 2, 'zwei state-Objekte');
    assert.ok(rows.every(o => o.includes('"state"')));
    r.disconnect();
});

test('binaer-sicheres File-Storage (writeFile -> SET binary, getBuffer)', async () => {
    // ioBroker speichert Dateien via SET auf dem File-Namespace io.f.<id>$%$<name>$%$data
    // mit rohem Buffer (_setBinaryState). Pruefen: beliebige Bytes (inkl. 0x00, \r\n, non-utf8).
    const r = connect();
    const fileKey = 'io.f.vis.0/main/view.png$%$data';
    const bin = Buffer.from([0x00, 0xff, 0x0d, 0x0a, 0x89, 0x50, 0x4e, 0x47, 0x00, 0x42]);
    await r.set(fileKey, bin);
    const back = await r.getBuffer(fileKey);
    assert.ok(Buffer.isBuffer(back));
    assert.deepEqual([...back], [...bin], 'Binaerdaten muessen byte-genau zurueckkommen');
    r.disconnect();
});

test('redlock acquire/extend/release (Primary-Host-Election)', async () => {
    const r = connect();
    const acquire = await r.script('LOAD', '-- REDLOCK SCRIPT\nif redis.call("exists", key) == 1 then return 0 end');
    const extend = await r.script('LOAD', '-- REDLOCK SCRIPT\nif redis.call("get", key) ~= KEYS[2] then return 0 end');
    const release = await r.script('LOAD', '-- REDLOCK SCRIPT\nredis.call("publish", "__keyevent@".."expired")');
    const key = 'meta.objects.primaryHost';

    assert.equal(await r.evalsha(acquire, 3, key, 'hostA', '5000'), 1, 'acquire durch hostA');
    assert.equal(await r.evalsha(acquire, 3, key, 'hostB', '5000'), 0, 'hostB blockiert');
    assert.equal(await r.evalsha(extend, 3, key, 'hostA', '5000'), 1, 'hostA extend');
    assert.equal(await r.evalsha(extend, 3, key, 'hostB', '5000'), 0, 'hostB extend verweigert');
    await r.evalsha(release, 4, key, 'hostA', '0', key);
    assert.equal(await r.evalsha(acquire, 3, key, 'hostB', '5000'), 1, 'nach release: hostB');
    r.disconnect();
});
