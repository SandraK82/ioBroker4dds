// Erzeugt aus dataset.json den Synthese-Report (Markdown): Aggregate, Archetyp-/
// Merkmal-Gruppen, Common-Libs je Gruppe, repräsentative Per-Adapter-Beispiele.
// Die vollständigen Per-Adapter-Daten bleiben in dataset.json.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const data = JSON.parse(readFileSync(join(here, 'dataset.json'), 'utf8'));
const ok = data.filter(r => !r.error);

const COMMON_LIBS = {
    'A-Producer': {
        lib: 'iob-device-sdk',
        loest: 'Geräte-/Protokoll-Adapter: hochfrequentes Schreiben vieler States, Objekt-Baum-Anlage, Reconnect.',
        bietet: 'Typed keyed-Topic-Writer (Batch, Shared-Memory/Binär-CDR), deklarative Objekt-Baum-Definition, Reconnect-/Lifecycle-Helfer, dataSource-Polling-Scheduler.',
    },
    'B-Logic': {
        lib: 'iob-logic-sdk',
        loest: 'Logik-/Skript-Adapter: Pattern-Reaktion, State-Lesen/Schreiben, sendTo.',
        bietet: 'ContentFilteredTopic-Subscriptions (Filter im Bus statt JS), typisierter State-Zugriff, DDS-RPC-sendTo, Least-Privilege-Sandbox.',
    },
    'C-Persister': {
        lib: '(kein eigener Store) → zeroDDS-Durability-Service',
        loest: 'history/sql/influxdb: heute drei konkurrierende Stores.',
        bietet: 'Ein Tiered Store (Memory→SQLite→DuckDB/Parquet), getHistory-RPC, Retention-QoS — Adapter werden zu dünnen Frontends.',
    },
    'D-Interface': {
        lib: 'iob-bridge-sdk + Standard-Bridges',
        loest: 'web/simple-api/ws/mqtt/cloud: je eigener Server + eigene Auth.',
        bietet: 'Standard-Bridges (WS/MQTT/CoAP/gRPC, TLS 1.3, JWT/mTLS), vereinheitlichte Auth/JSON-RPC — kein bespoke Server je Adapter.',
    },
    'E-Manager': {
        lib: 'iob-governance-sdk',
        loest: 'admin/cloud/discovery/backitup: Verwaltung, ACL/Encryption-UI, Fernzugriff.',
        bietet: 'Governance/Permissions-Editor (kein Enforcer), per-Teilnehmer-Identität, Routing/Bridge statt proprietärem Relay.',
    },
};

const pct = (n, d) => `${((100 * n) / d).toFixed(0)}%`;
const dist = key => {
    const m = {};
    for (const r of ok) m[r[key] || '?'] = (m[r[key] || '?'] || 0) + 1;
    return Object.entries(m).sort((a, b) => b[1] - a[1]);
};
const byArch = a => ok.filter(r => r.archetype === a);

let md = `# Per-Adapter-Report — ioBroker-Ökosystem (Workstream C)

Automatisch erzeugt aus \`tools/adapter-report/\` (Analyzer über die offizielle Registry).
Vollständige Per-Adapter-Daten: \`dataset.json\`. Generieren: \`node run-scan.mjs && node report.mjs\`.

## 1. Überblick
- Adapter analysiert: **${ok.length}** von ${data.length} (Code geholt: ${ok.filter(r => r.codeAnalyzed).length}, Fehler/unerreichbar: ${data.length - ok.length})
- Nutzt verschlüsselte Config (Secrets): **${ok.filter(r => r.security?.usesEncryptedConfig).length}**
- connectionType=cloud: **${ok.filter(r => r.connectionType === 'cloud').length}**

### Archetyp-Verteilung
${dist('archetype').map(([k, v]) => `- **${k}**: ${v} (${pct(v, ok.length)})`).join('\n')}

### Bus-API-Nutzung (Adapter, die das API nutzen)
${['writeStates', 'readStates', 'subscribe', 'objectsWrite', 'objectsRead', 'messaging', 'encryption', 'events']
        .map(k => `- \`${k}\`: ${ok.filter(r => (r.busApi?.[k] || 0) > 0).length}`)
        .join('\n')}

## 2. Befund: alle Adapter teilen dasselbe Grundproblem
Jeder Adapter spricht den **built-in-Redis-Bus** mit **vollem Zugriff** (ACL ist client-seitig/
Ehrensystem). Es gibt **keine** Bus-seitige Einschränkung, welche Systemdaten ein Adapter
lesen/schreiben darf. Genau hier setzt das nachgelagerte ACL/Sec-Add-on an (Workstream B):
Least-Privilege-Grants je Adapter (z. B. nur \`io.<name>.*\` + benötigte Fremd-Topics).

## 3. Gemeinsame Merkmale → Adaptergruppen → Common-Libs
`;

for (const [arch, info] of Object.entries(COMMON_LIBS)) {
    const grp = byArch(arch);
    const examples = grp.slice(0, 12).map(r => r.name).join(', ');
    md += `
### ${arch} — ${grp.length} Adapter
**Gemeinsame Merkmale:** ${info.loest}
**Common-Lib \`${info.lib}\`:** ${info.bietet}
**Beispiele:** ${examples}${grp.length > 12 ? ' …' : ''}
`;
}

md += `
## 4. Bessere Implementierung statt built-in-Redis (je Archetyp)
| Archetyp | Substrat-Mapping | Least-Privilege | Transport |
|---|---|---|---|
`;
for (const arch of Object.keys(COMMON_LIBS)) {
    const sample = byArch(arch)[0];
    if (!sample) continue;
    md += `| ${arch} | ${sample.better.substrate} | ${sample.better.leastPrivilege.replace(sample.name, '<name>')} | ${sample.better.transport} |\n`;
}

md += `
## 5. Per-Adapter (Auszug — Top-Nutzer je Archetyp; Volldaten in dataset.json)
`;
for (const arch of Object.keys(COMMON_LIBS)) {
    const top = byArch(arch)
        .filter(r => r.busApi)
        .sort((a, b) => (b.busApi.writeStates + b.busApi.subscribe) - (a.busApi.writeStates + a.busApi.subscribe))
        .slice(0, 5);
    if (!top.length) continue;
    md += `\n**${arch}:**\n`;
    for (const r of top) {
        const a = r.busApi;
        md += `- \`${r.name}\` (${r.type}): write=${a.writeStates} read=${a.readStates} sub=${a.subscribe} obj=${a.objectsWrite + a.objectsRead} msg=${a.messaging} enc=${a.encryption}${r.security.usesEncryptedConfig ? ' [secrets]' : ''}${r.connectionType === 'cloud' ? ' [cloud]' : ''}\n`;
    }
}

writeFileSync(join(here, 'adapter-report.md'), md);
console.error(`Report geschrieben: tools/adapter-report/adapter-report.md (${ok.length} Adapter)`);
