// P3: TLS + JWT auf der Schnittstellen-Bridge. Self-signed Cert via openssl,
// HS256-JWT mit exp. Beweist verschluesselten Transport + JWT-Auth vor dem Substrat.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { setTimeout as sleep } from 'node:timers/promises';
import https from 'node:https';
import crypto from 'node:crypto';
import Redis from 'ioredis';
import { createBridge } from '../../packages/iob-bridge/http-bridge.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63911;
const SECRET = 'jwt-secret-xyz';
let server, redis, bridge, port, tmp;

const b64url = o => Buffer.from(JSON.stringify(o)).toString('base64url');
function makeJwt(payload, secret) {
    const h = b64url({ alg: 'HS256', typ: 'JWT' });
    const p = b64url(payload);
    const sig = crypto.createHmac('sha256', secret).update(`${h}.${p}`).digest('base64url');
    return `${h}.${p}.${sig}`;
}
function httpsReq(method, path, token, body) {
    return new Promise((res, rej) => {
        const r = https.request(
            { host: '127.0.0.1', port, method, path, rejectUnauthorized: false, headers: token ? { authorization: `Bearer ${token}` } : {} },
            resp => { let d = ''; resp.on('data', c => (d += c)); resp.on('end', () => res({ status: resp.statusCode, body: d })); },
        );
        r.on('error', rej);
        if (body) r.write(body);
        r.end();
    });
}

before(async () => {
    server = spawn(bin, [], { env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' }, stdio: 'ignore' });
    await sleep(500);
    redis = new Redis({ host: '127.0.0.1', port: PORT, maxRetriesPerRequest: 2 });
    tmp = mkdtempSync(join(tmpdir(), 'dds4iob-tls-'));
    const cert = join(tmp, 'c.pem'), key = join(tmp, 'k.pem');
    execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', key, '-out', cert, '-days', '1', '-subj', '/CN=localhost'], { stdio: 'ignore' });
    bridge = createBridge({ redis, jwtSecret: SECRET, tls: { cert: readFileSync(cert), key: readFileSync(key) } });
    await new Promise(r => bridge.listen(0, '127.0.0.1', r));
    port = bridge.address().port;
});
after(() => { bridge?.close(); redis?.disconnect(); server?.kill('SIGTERM'); if (tmp) rmSync(tmp, { recursive: true, force: true }); });

test('gueltiges JWT ueber TLS -> 200 + State-Roundtrip', async () => {
    const jwt = makeJwt({ sub: 'web.0', exp: Math.floor(Date.now() / 1000) + 3600 }, SECRET);
    const post = await httpsReq('POST', '/v1/state/tls.0.x', jwt, JSON.stringify({ val: 7, ack: true }));
    assert.equal(post.status, 204);
    const get = await httpsReq('GET', '/v1/state/tls.0.x', jwt);
    assert.equal(get.status, 200);
    assert.equal(JSON.parse(get.body).val, 7);
});

test('falsch signiertes JWT -> 401', async () => {
    const bad = makeJwt({ sub: 'web.0', exp: Math.floor(Date.now() / 1000) + 3600 }, 'falsches-secret');
    const r = await httpsReq('GET', '/v1/health', bad);
    assert.equal(r.status, 401);
});

test('abgelaufenes JWT -> 401', async () => {
    const expired = makeJwt({ sub: 'web.0', exp: Math.floor(Date.now() / 1000) - 10 }, SECRET);
    const r = await httpsReq('GET', '/v1/health', expired);
    assert.equal(r.status, 401);
});
