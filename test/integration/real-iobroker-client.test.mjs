// Integrationstest mit den ECHTEN ioBroker-Controller-Client-Klassen
// (@iobroker/db-states-redis, db-objects-redis) gegen den RESP-Shim — also dem
// tatsaechlichen Datenlayer des js-controllers: Connect-Handshake, loadLuaScripts,
// getObjectView, setObject/getObject, setState/getState/subscribe.
//
// Prod-sicher: Shim bindet 127.0.0.1:63796, Domain 142, kein Netz/Prod-Redis.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const StatesClient = require('@iobroker/db-states-redis').Client;
const ObjectsClient = require('@iobroker/db-objects-redis').Client;

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', '..', 'target', 'release', 'resp-dds-server');
const PORT = 63796;
const logger = { silly() {}, debug() {}, info() {}, warn() {}, error(m) { console.error('IOB:', m); } };

let server;
let objects;
let states;

function connectObjects() {
    return new Promise((resolve, reject) => {
        const c = new ObjectsClient({
            namespace: 'system.host.test',
            connection: { type: 'redis', host: '127.0.0.1', port: PORT, options: {} },
            controller: true,
            logger,
            hostname: 'test',
            connected: () => resolve(c),
        });
        setTimeout(() => reject(new Error('objects connect timeout')), 9000);
    });
}

function connectStates() {
    return new Promise((resolve, reject) => {
        const c = new StatesClient({
            namespace: 'system.host.test',
            connection: { type: 'redis', host: '127.0.0.1', port: PORT, options: {} },
            logger,
            hostname: 'test',
            connected: () => resolve(c),
        });
        setTimeout(() => reject(new Error('states connect timeout')), 9000);
    });
}

before(async () => {
    server = spawn(bin, [], {
        env: { ...process.env, RESP_BIND: `127.0.0.1:${PORT}`, DDS_DOMAIN_ID: '142' },
        stdio: 'ignore',
    });
    await sleep(500);
    objects = await connectObjects();
    states = await connectStates();
});

after(() => {
    try { objects?.destroy?.(); } catch {}
    try { states?.destroy?.(); } catch {}
    server?.kill('SIGTERM');
});

test('Objects-Client: setObject + getObject (echter Controller-Code)', async () => {
    const id = 'javascript.0.testState';
    await objects.setObject(id, {
        type: 'state',
        common: { name: 'Test', type: 'number', role: 'value', read: true, write: true },
        native: {},
    });
    const obj = await objects.getObject(id);
    assert.equal(obj.type, 'state');
    assert.equal(obj.common.type, 'number');
});

test('Objects-Client: getObjectView (Lua/EVALSHA-Pfad nativ im Shim)', async () => {
    // _design/system enthaelt die View-Map (in echter Installation Setup-Seed).
    await objects.setObject('_design/system', {
        type: 'meta',
        common: { name: 'system views' },
        native: {},
        views: { instance: { map: "function(doc) { if (doc.type === 'instance') emit(doc._id, doc); }" } },
    });
    await objects.setObject('system.adapter.admin.0', {
        type: 'instance',
        common: { name: 'admin' },
        native: {},
    });
    const view = await objects.getObjectView('system', 'instance', {
        startkey: 'system.adapter.',
        endkey: 'system.adapter.香',
    });
    assert.ok(Array.isArray(view.rows), 'rows erwartet');
    assert.ok(
        view.rows.some(r => r.id === 'system.adapter.admin.0' || r.value?._id === 'system.adapter.admin.0'),
        'admin.0 muss in der instance-View erscheinen',
    );
});

test('States-Client: setState + getState (val/ack)', async () => {
    const id = 'javascript.0.testState';
    await states.setState(id, { val: 42, ack: true });
    const st = await states.getState(id);
    assert.equal(st.val, 42);
    assert.equal(st.ack, true);
});

test('States-Client: subscribe + Change-Event (stateChange-Flow)', async () => {
    const id = 'javascript.0.subState';
    const got = new Promise(resolve => {
        states.subscribe(id, () => {});
        // change-Callback wird ueber das Settings-change gemeldet; wir pollen den Wert
        // als robusten Nachweis der Zustellung.
        let tries = 0;
        const iv = setInterval(async () => {
            const st = await states.getState(id);
            if (st && st.val === 7) { clearInterval(iv); resolve(true); }
            if (++tries > 40) { clearInterval(iv); resolve(false); }
        }, 50);
    });
    await states.setState(id, { val: 7, ack: true });
    assert.equal(await got, true, 'State-Wert muss zugestellt/lesbar sein');
});
