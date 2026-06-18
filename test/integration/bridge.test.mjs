// A4: vereinheitlichte HTTP-Bridge vor dem Substrat — Auth-Hook + State-Zugriff
// über HTTP, gebrückt auf den Shim. Beweist die D-Interface-Konsolidierung.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';
import { createBridge } from '../../packages/iob-bridge/http-bridge.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63891;
const TOKEN = 'geheim';
let server, redis, bridge, baseUrl;

before(async () => {
    server = spawn(bin, [], { env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' }, stdio: 'ignore' });
    await sleep(500);
    redis = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });
    bridge = createBridge({ redis, token: TOKEN });
    await new Promise(r => bridge.listen(0, '127.0.0.1', r));
    baseUrl = `http://127.0.0.1:${bridge.address().port}`;
});
after(() => { bridge?.close(); redis?.disconnect(); server?.kill('SIGTERM'); });

test('Auth-Hook: ohne Token 401, mit Token 200', async () => {
    const no = await fetch(`${baseUrl}/v1/health`);
    assert.equal(no.status, 401);
    const yes = await fetch(`${baseUrl}/v1/health`, { headers: { authorization: `Bearer ${TOKEN}` } });
    assert.equal(yes.status, 200);
});

test('State via HTTP -> Substrat -> via ioredis sichtbar (und zurueck)', async () => {
    const h = { authorization: `Bearer ${TOKEN}` };
    // POST State ueber die Bridge
    const post = await fetch(`${baseUrl}/v1/state/bridge.0.lamp`, { method: 'POST', headers: h, body: JSON.stringify({ val: true, ack: false }) });
    assert.equal(post.status, 204);
    // direkt am Substrat sichtbar
    const raw = await redis.get('io.bridge.0.lamp');
    assert.equal(JSON.parse(raw).val, true);
    // GET ueber die Bridge liefert es zurueck
    const get = await fetch(`${baseUrl}/v1/state/bridge.0.lamp`, { headers: h });
    const body = await get.json();
    assert.equal(body.val, true);
});
