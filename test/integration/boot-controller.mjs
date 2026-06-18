// Boot-Harness: seedet minimale Base-Objekte ueber die ECHTEN ioBroker-Clients und
// startet dann den ECHTEN js-controller-Prozess ausschliesslich gegen den Shim.
// Erwartet einen laufenden Shim auf 127.0.0.1:63831. Self-terminating.
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
import { createRequire } from 'node:module';
import os from 'node:os';

const require = createRequire(import.meta.url);
const ObjectsClient = require('@iobroker/db-objects-redis').Client;
const StatesClient = require('@iobroker/db-states-redis').Client;

const here = dirname(fileURLToPath(import.meta.url));
const PORT = 63831;
const dataDir = join(here, '..', '.data', 'iob');
const controllerJs = join(here, 'node_modules', 'iobroker.js-controller', 'controller.js');
const hostname = os.hostname();
const logger = { silly() {}, debug() {}, info() {}, warn() {}, error(m) { console.error('SEED:', m); } };
const conn = { type: 'redis', host: '127.0.0.1', port: PORT, options: {} };

function mkObjects() {
    return new Promise((res, rej) => {
        const c = new ObjectsClient({ namespace: 'setup', connection: conn, controller: true, logger, hostname, connected: () => res(c) });
        setTimeout(() => rej(new Error('objects timeout')), 9000);
    });
}
function mkStates() {
    return new Promise((res, rej) => {
        const c = new StatesClient({ namespace: 'setup', connection: conn, logger, hostname, connected: () => res(c) });
        setTimeout(() => rej(new Error('states timeout')), 9000);
    });
}

const view = type => ({ map: `function(doc) { if (doc.type === '${type}') emit(doc._id, doc); }` });

async function seed() {
    const objects = await mkObjects();
    const states = await mkStates();
    await objects.setObject('system.config', {
        type: 'config', common: { name: 'system.config', language: 'de', defaultNewAcl: { object: 0x664, state: 0x664, file: 0x664, owner: 'system.user.admin', ownerGroup: 'system.group.administrator' } },
        native: { secret: '0123456789abcdef0123456789abcdef0123456789abcdef' }, acl: { object: 0x664, owner: 'system.user.admin', ownerGroup: 'system.group.administrator' },
    });
    await objects.setObject('system.meta.uuid', { type: 'meta', common: { name: 'uuid', type: 'uuid' }, native: { uuid: 'test-uuid-0001' } });
    await objects.setObject('_design/system', {
        type: 'meta', common: { name: 'system views' }, native: {},
        views: { host: view('host'), instance: view('instance'), adapter: view('adapter'), enum: view('enum'), channel: view('channel'), device: view('device'), state: view('state'), group: view('group'), user: view('user'), config: view('config'), meta: view('meta') },
    });
    await objects.setObject('_design/script', { type: 'meta', common: { name: 'script views' }, native: {}, views: { javascript: view('script') } });
    await objects.setObject('system.group.administrator', { type: 'group', common: { name: 'Administrator', members: ['system.user.admin'], acl: {} }, native: {}, acl: { object: 0x664, owner: 'system.user.admin', ownerGroup: 'system.group.administrator' } });
    await objects.setObject('system.user.admin', { type: 'user', common: { name: 'admin', enabled: true, password: '' }, native: {}, acl: { object: 0x664, owner: 'system.user.admin', ownerGroup: 'system.group.administrator' } });
    console.log('SEED: base objects geschrieben');
    objects.destroy?.(); states.destroy?.();
    await sleep(200);
}

function writeConfig() {
    rmSync(dataDir, { recursive: true, force: true });
    mkdirSync(dataDir, { recursive: true });
    const dbsec = { type: 'redis', host: '127.0.0.1', port: PORT, connectTimeout: 5000, options: { db: 0, family: 0 } };
    writeFileSync(join(dataDir, 'iobroker.json'), JSON.stringify({
        system: { hostname: '', instanceStartInterval: 2000, compactGroupController: false, allowShellCommands: false, memoryLimitMB: 0, hostTimeout: 5000, statisticsInterval: 0, checkDiskInterval: 0 },
        objects: dbsec, states: dbsec, log: { level: 'info', maxDays: 7, noStdout: false, transport: {} }, dataDir: '', dnsResolution: 'ipv4first',
    }, null, 2));
}

const main = async () => {
    writeConfig();
    await seed();
    console.log('--- starte js-controller ---');
    const child = spawn('node', [controllerJs], {
        env: { ...process.env, IOBROKER_DATA_DIR: dataDir },
        stdio: ['ignore', 'pipe', 'pipe'],
    });
    let out = '';
    child.stdout.on('data', d => { out += d; process.stdout.write(d); });
    child.stderr.on('data', d => { out += d; process.stderr.write(d); });
    await sleep(12000);

    // Pruefen, ob der Controller sein Host-Objekt/alive angelegt hat
    const objects = await mkObjects();
    const states = await mkStates();
    let aliveState = null, hostObj = null;
    try { hostObj = await objects.getObject(`system.host.${hostname}`); } catch {}
    try { aliveState = await states.getState(`system.host.${hostname}.alive`); } catch {}
    console.log('=== ERGEBNIS ===');
    console.log('host-Objekt angelegt:', !!hostObj, hostObj ? `(type=${hostObj.type})` : '');
    console.log('host.alive:', JSON.stringify(aliveState));
    const booted = out.includes('starting') || out.includes('iobroker.js-controller version') || !!hostObj;
    console.log('boot-Indikator im Log:', booted);
    objects.destroy?.(); states.destroy?.();
    child.kill('SIGTERM');
    await sleep(500);
    process.exit(0);
};
main().catch(e => { console.error('BOOT-HARNESS-FEHLER:', e); process.exit(1); });
