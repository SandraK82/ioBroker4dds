import { test } from 'node:test';
import assert from 'node:assert/strict';
import { extractBusApi, deriveArchetype, assess } from './analyze.mjs';

test('extractBusApi zählt Bus-API-Nutzung', () => {
    const src = `
        await this.setState('x', 1, true);
        this.setStateAsync('y', 2);
        const v = await this.getState('x');
        this.subscribeStates('*');
        this.sendTo('history.0', 'getHistory', {});
        this.on('stateChange', (id, st) => {});
        const pw = await this.getEncryptedConfig('password');
        await this.getObjectView('system', 'state', {});
    `;
    const api = extractBusApi(src);
    assert.equal(api.writeStates, 2);
    assert.equal(api.readStates, 1);
    assert.equal(api.subscribe, 1);
    assert.equal(api.messaging, 1);
    assert.equal(api.events, 1);
    assert.equal(api.encryption, 1);
    assert.equal(api.objectsRead, 1);
});

test('deriveArchetype trifft die Archetypen', () => {
    assert.equal(deriveArchetype({ name: 'history', type: 'storage' }, {}), 'C-Persister');
    assert.equal(deriveArchetype({ name: 'admin', type: 'general' }, {}), 'E-Manager');
    assert.equal(deriveArchetype({ name: 'web', type: 'communication' }, {}), 'D-Interface');
    assert.equal(deriveArchetype({ name: 'javascript', type: 'logic' }, {}), 'B-Logic');
    assert.equal(deriveArchetype({ name: 'hm-rpc', type: 'iot-systems' }, { writeStates: 10, subscribe: 1 }), 'A-Producer');
});

test('assess liefert Sicherheits- und Besser-Implementierungs-Felder', () => {
    const meta = { name: 'hm-rpc', type: 'iot-systems', connectionType: 'local', messagebox: false };
    const a = assess(meta, { encryption: 0 }, 'A-Producer');
    assert.match(a.security.busRestriction, /Ehrensystem/);
    assert.match(a.better.leastPrivilege, /io\.hm-rpc\.\*/);
    assert.match(a.better.transport, /Shared-Memory/);
});
