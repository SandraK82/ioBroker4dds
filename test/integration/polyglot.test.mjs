// Polyglot-Interop: ein Python-Adapter (raw RESP, keine npm-Deps) und ein
// Node/ioredis-Client teilen State über denselben Shim. Beweist: Adapter in
// beliebiger Sprache auf einem gemeinsamen Substrat.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import Redis from 'ioredis';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const pyAdapter = join(here, '..', '..', 'examples', 'py-adapter', 'iob_dds.py');
const PORT = 63841;
const env = { ...process.env, IOB_HOST: '127.0.0.1', IOB_PORT: String(PORT) };
let server, havePython = false;

function py(args) {
    return spawnSync('python3', [pyAdapter, ...args], { env, encoding: 'utf8' });
}

before(async () => {
    havePython = spawnSync('python3', ['--version'], { encoding: 'utf8' }).status === 0;
    server = spawn(bin, [], { env: { ...env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' }, stdio: 'ignore' });
    await sleep(500);
});

after(() => server?.kill('SIGTERM'));

test('Python-Adapter schreibt State, Node liest ihn (polyglot)', async t => {
    if (!havePython) return t.skip('python3 nicht verfügbar');
    const set = py(['set', 'py-adapter.0.temperature', '21.5']);
    assert.equal(set.status, 0, `py set fehlgeschlagen: ${set.stderr}`);

    const r = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });
    const raw = await r.get('io.py-adapter.0.temperature');
    r.disconnect();
    assert.ok(raw, 'Node muss den von Python geschriebenen State sehen');
    const state = JSON.parse(raw);
    assert.equal(state.val, 21.5);
    assert.equal(state.from, 'system.adapter.py-adapter.0');
});

test('Node schreibt State, Python-Adapter liest ihn (polyglot)', async t => {
    if (!havePython) return t.skip('python3 nicht verfügbar');
    const r = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });
    await r.set('io.js-adapter.0.cmd', JSON.stringify({ val: 'on', ack: false }));
    r.disconnect();

    const get = py(['get', 'js-adapter.0.cmd']);
    assert.equal(get.status, 0, `py get fehlgeschlagen: ${get.stderr}`);
    const state = JSON.parse(get.stdout.trim());
    assert.equal(state.val, 'on');
    assert.equal(state.ack, false);
});
