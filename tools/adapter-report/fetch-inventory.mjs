// Holt das offizielle ioBroker-Adapter-Inventar (sources-dist.json) und schreibt
// eine schlanke inventory.json: { name, type, metaUrl, repo } je Adapter.
// Basis für den Per-Adapter-Report (Workstream C). Reproduzierbar:  node fetch-inventory.mjs
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const SRC = 'https://raw.githubusercontent.com/ioBroker/ioBroker.repositories/master/sources-dist.json';

const res = await fetch(SRC);
if (!res.ok) throw new Error(`registry fetch failed: ${res.status}`);
const reg = await res.json();

const inventory = Object.entries(reg)
    .filter(([name]) => name && name !== '_repoInfo')
    .map(([name, e]) => {
        // metaUrl -> Repo ableiten (…/ioBroker.<name>/<branch>/io-package.json)
        const meta = e.meta || '';
        const repo = meta.replace(/\/raw\.githubusercontent\.com\//, '/github.com/').replace(/\/(master|main)\/io-package\.json$/, '');
        return { name, type: e.type || '?', metaUrl: meta, repo };
    })
    .sort((a, b) => a.name.localeCompare(b.name));

const types = {};
for (const a of inventory) types[a.type] = (types[a.type] || 0) + 1;

writeFileSync(join(here, 'inventory.json'), JSON.stringify(inventory, null, 1));
writeFileSync(join(here, 'inventory-types.json'), JSON.stringify(types, null, 1));
console.log(`inventory.json: ${inventory.length} Adapter, ${Object.keys(types).length} Typen`);
