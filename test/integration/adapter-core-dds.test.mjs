// A3: adapter-core-dds Strategy-Hook — der RESP-Transport gegen den Shim, und die
// Capability-Flag-Auswahl. Beweist den austauschbaren Transport unter adapter-core.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';
import { createTransport, RespTransport, NativeDdsTransport } from '../../packages/adapter-core-dds/transport.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63881;
let server;

before(async () => {
    server = spawn(bin, [], { env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' }, stdio: 'ignore' });
    await sleep(500);
});
after(() => server?.kill('SIGTERM'));

test('Capability-Flag waehlt den Transport', () => {
    const redis = new Redis({ host: '127.0.0.1', port: PORT, lazyConnect: true });
    assert.ok(createTransport('legacy', { redis }) instanceof RespTransport);
    assert.throws(() => createTransport('native-dds-aware', { redis }), /@zerodds\/node|nicht bereitgestellt/);
    redis.disconnect();
});

test('RespTransport: setState/getState + setObject/getObject gegen den Shim', async () => {
    const redis = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });
    const t = createTransport('legacy', { redis });
    assert.equal(t.backend, 'resp');

    await t.setObject('acdds.0.temp', { type: 'state', common: { type: 'number' } });
    const obj = await t.getObject('acdds.0.temp');
    assert.equal(obj.common.type, 'number');

    await t.setState('acdds.0.temp', { val: 23, ack: true });
    const st = await t.getState('acdds.0.temp');
    assert.equal(st.val, 23);
    assert.equal(st.ack, true);
    redis.disconnect();
});
