// Fährt den Analyzer über das gesamte Adapter-Inventar (Concurrency-Pool) und
// schreibt dataset.json (Per-Adapter-Reports) + dataset-stats.json (Aggregate).
// Reproduzierbar:  node run-scan.mjs
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { analyzeAdapter } from './analyze.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const inventory = JSON.parse(readFileSync(join(here, 'inventory.json'), 'utf8'));
const CONCURRENCY = 12;

const results = new Array(inventory.length);
let next = 0;
let done = 0;

async function worker() {
    while (next < inventory.length) {
        const i = next++;
        try {
            results[i] = await analyzeAdapter(inventory[i]);
        } catch (e) {
            results[i] = { name: inventory[i].name, type: inventory[i].type, error: String(e?.message || e) };
        }
        done++;
        if (done % 50 === 0) console.error(`  ${done}/${inventory.length}`);
    }
}

console.error(`Scan über ${inventory.length} Adapter, Concurrency ${CONCURRENCY} …`);
await Promise.all(Array.from({ length: CONCURRENCY }, worker));

writeFileSync(join(here, 'dataset.json'), JSON.stringify(results, null, 0));

// Aggregate
const stats = { total: results.length, codeAnalyzed: 0, errors: 0, archetypes: {}, types: {}, busApiTotals: {}, usesEncryptedConfig: 0, hasMessagebox: 0, cloud: 0 };
for (const r of results) {
    if (r.error) { stats.errors++; continue; }
    if (r.codeAnalyzed) stats.codeAnalyzed++;
    stats.archetypes[r.archetype] = (stats.archetypes[r.archetype] || 0) + 1;
    stats.types[r.type] = (stats.types[r.type] || 0) + 1;
    if (r.security?.usesEncryptedConfig) stats.usesEncryptedConfig++;
    if (r.messagebox) stats.hasMessagebox++;
    if (r.connectionType === 'cloud') stats.cloud++;
    for (const [k, v] of Object.entries(r.busApi || {})) stats.busApiTotals[k] = (stats.busApiTotals[k] || 0) + (v > 0 ? 1 : 0);
}
writeFileSync(join(here, 'dataset-stats.json'), JSON.stringify(stats, null, 1));
console.error('FERTIG. Stats:', JSON.stringify(stats));
