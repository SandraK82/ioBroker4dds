// Tests für den prod-safety-Scanner. Läuft mit: node --test test/prod-safety/
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { scan, RULES } from './scan.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = join(here, '..', '..');
const fixtures = join(here, 'fixtures');

test('erkennt verbotene Muster in der bad-Fixture', () => {
    const v = scan(fixtures, { scopes: ['bad.compose.yml'], excludes: [] });
    const ids = new Set(v.map(x => x.rule));
    assert.ok(ids.has('multicast-iobroker-multihost'), 'Multicast 239.255.255.250 muss erkannt werden');
    assert.ok(ids.has('dds-domain-zero'), 'Domain 0 muss erkannt werden');
    assert.ok(ids.has('prod-redis-port'), 'Prod-Redis-Port muss erkannt werden');
});

test('akzeptiert die good-Fixture (Domain 142, loopback, Port 63xxx)', () => {
    const v = scan(fixtures, { scopes: ['good.compose.yml'], excludes: [] });
    assert.equal(v.length, 0, `good-Fixture darf sauber sein, gefunden: ${JSON.stringify(v)}`);
});

test('Domain 142 löst NICHT die Domain-0-Regel aus', () => {
    const rule = RULES.find(r => r.id === 'dds-domain-zero');
    assert.equal(rule.re.test('domain: 142'), false);
    assert.equal(rule.re.test('domain: 0'), true);
});

test('Dev-Port 63790 löst NICHT die Prod-Port-Regel aus', () => {
    const rule = RULES.find(r => r.id === 'prod-redis-port');
    assert.equal(rule.re.test('host:63790'), false);
    assert.equal(rule.re.test('host:6379'), true);
});

test('verschachtelte node_modules werden auf jeder Ebene ignoriert', () => {
    // Dependencies enthalten legitim Port 6379 (z. B. ioredis-Default) — nie ein Verstoss.
    const v = scan(repoRoot, { scopes: ['test/integration'], excludes: [] });
    assert.equal(v.length, 0, `node_modules-Treffer durchgelassen:\n${JSON.stringify(v)}`);
});

test('das echte Repo ist prod-safe', () => {
    const v = scan(repoRoot);
    assert.equal(v.length, 0, `Repo enthält verbotene Muster:\n${v.map(x => `${x.file}:${x.line} ${x.rule}`).join('\n')}`);
});
