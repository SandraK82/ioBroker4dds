// Durability-Service: der Shim historisiert history-aktivierte States und
// beantwortet getHistory selbst (statt history/sql/influx-Adapter) — über den
// messagebox-RPC, genau wie ein history-Adapter es täte.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63871;
let server;

before(async () => {
    server = spawn(bin, [], { env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' }, stdio: 'ignore' });
    await sleep(500);
});
after(() => server?.kill('SIGTERM'));

test('getHistory wird vom Durability-Service beantwortet', async () => {
    const w = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });
    const sub = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });

    // history-aktiviertes Objekt (common.custom nicht leer)
    await w.set('cfg.o.javascript.0.t', JSON.stringify({ type: 'state', common: { custom: { 'history.0': { enabled: true } } } }));
    // drei historisierte States
    for (const [ts, val] of [[100, 1], [200, 2], [300, 3]]) {
        await w.set('io.javascript.0.t', JSON.stringify({ val, ack: true, ts }));
    }

    // Antwort-Kanal abonnieren
    const reply = new Promise(res => sub.on('message', (ch, msg) => res({ ch, msg })));
    await sub.subscribe('messagebox.system.adapter.web.0');
    await sleep(100);

    // getHistory wie ein Client es sendet
    await w.publish('messagebox.system.adapter.history.0', JSON.stringify({
        command: 'getHistory',
        message: { id: 'javascript.0.t', options: { start: 0, end: 1000 } },
        from: 'system.adapter.web.0',
        callback: { id: 42, ack: false },
    }));

    const ev = await Promise.race([reply, sleep(3000).then(() => null)]);
    assert.ok(ev, 'getHistory-Antwort muss ankommen');
    const r = JSON.parse(ev.msg);
    assert.equal(r.command, 'getHistory');
    assert.equal(r.callback.ack, true);
    assert.equal(r.callback.id, 42);
    assert.equal(r.message.result.length, 3, 'drei Samples');
    assert.deepEqual(r.message.result.map(s => s.val), [1, 2, 3]);
    w.disconnect();
    sub.disconnect();
});
