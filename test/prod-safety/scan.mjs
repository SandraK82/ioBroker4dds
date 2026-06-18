// prod-safety scanner — verhindert, dass Dev/Test-Artefakte die produktive
// Multi-Instance-ioBroker im Netz erreichen können. Läuft als erstes CI-Gate
// und lokal vor jedem Lauf. Keine externen Dependencies (Node ESM, linux+win).
//
// Es scannt operative Dateien (test/, docker/, CI-/Compose-/Env-Configs) auf
// verbotene Muster. docs/ und reference/ sind ausgenommen (dort werden die
// Muster bewusst erklärt). Exit-Code != 0 bei Fund.

import { readFileSync, readdirSync, statSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';

export const RULES = [
    {
        id: 'multicast-iobroker-multihost',
        re: /239\.255\.255\.250/,
        msg: 'ioBroker-Multihost-Discovery-Multicast (239.255.255.250) — würde Prod-Hosts erreichen',
    },
    {
        id: 'multicast-range',
        re: /\b2(?:2[4-9]|3\d)\.\d{1,3}\.\d{1,3}\.\d{1,3}\b/,
        msg: 'IPv4-Multicast-Adresse in Test/Deploy-Config — Dev muss unicast/loopback nutzen',
    },
    {
        id: 'dds-domain-zero',
        re: /domain(?:[_-]?id)?["']?\s*[:=]\s*0\b/i,
        msg: 'DDS-Domain 0 (Prod-Default) — Dev/Test MUSS Domain 142 nutzen',
    },
    {
        id: 'dds-domain-zero-env',
        re: /\bDOMAIN(?:_ID)?\s*=\s*0\b/,
        msg: 'DDS-Domain 0 via Env — Dev/Test MUSS Domain 142 nutzen',
    },
    {
        id: 'prod-redis-port',
        re: /(?:port["']?\s*[:=]\s*|:)(?:6379|9000|9001)\b/i,
        msg: 'Prod-Redis/Objects/States-Port (6379/9000/9001) in Test-Config — Dev nutzt 63xxx',
    },
];

const SCAN_EXT = new Set(['.yml', '.yaml', '.json', '.toml', '.env', '.sh', '.rs', '.ts', '.js', '.mjs', '.cjs', '.conf']);
const DEFAULT_SCOPES = ['test', 'docker', '.gitlab-ci.yml', 'docker-compose.yml', 'compose.yml'];
// test/prod-safety enthält die Regeln, Fixtures und Tests selbst (alle nennen die
// Muster bewusst) — Meta-Tooling, keine Deploy-Config, daher vom Repo-Scan ausgenommen.
const DEFAULT_EXCLUDES = ['test/prod-safety', 'docs', 'reference'];
// Verzeichnisnamen, die auf JEDER Ebene uebersprungen werden (Dependencies/Builds).
const SEGMENT_EXCLUDES = new Set(['node_modules', 'target', '.git', 'dist', '.cargo']);

function shouldScanFile(path) {
    const dot = path.lastIndexOf('.');
    if (dot < 0) return false;
    return SCAN_EXT.has(path.slice(dot));
}

function walk(root, rel, excludes, out) {
    const abs = join(root, rel);
    let st;
    try {
        st = statSync(abs);
    } catch {
        return;
    }
    const relNorm = rel.split('\\').join('/');
    // Prefix-Ausschluss (z. B. docs, reference, test/prod-safety).
    if (excludes.some(e => relNorm === e || relNorm.startsWith(e + '/'))) return;
    // Segment-Ausschluss auf JEDER Ebene (z. B. verschachtelte node_modules).
    if (relNorm.split('/').some(seg => SEGMENT_EXCLUDES.has(seg))) return;
    if (st.isDirectory()) {
        for (const entry of readdirSync(abs)) walk(root, rel ? join(rel, entry) : entry, excludes, out);
    } else if (st.isFile() && shouldScanFile(relNorm)) {
        out.push(relNorm);
    }
}

function loadDenylistRules(root) {
    const p = join(root, 'test/prod-safety/denylist.json');
    if (!existsSync(p)) return [];
    const data = JSON.parse(readFileSync(p, 'utf8'));
    const rules = [];
    for (const host of data.prodHosts || []) {
        rules.push({ id: `denylist-host:${host}`, re: new RegExp(host.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')), msg: `Prod-Host/IP aus denylist: ${host}` });
    }
    return rules;
}

export function scan(root, { scopes = DEFAULT_SCOPES, excludes = DEFAULT_EXCLUDES } = {}) {
    const rules = [...RULES, ...loadDenylistRules(root)];
    const files = [];
    for (const scope of scopes) {
        if (!existsSync(join(root, scope))) continue;
        walk(root, scope, excludes, files);
    }
    const violations = [];
    for (const file of [...new Set(files)]) {
        const lines = readFileSync(join(root, file), 'utf8').split(/\r?\n/);
        lines.forEach((line, i) => {
            for (const rule of rules) {
                if (rule.re.test(line)) {
                    violations.push({ file, line: i + 1, rule: rule.id, msg: rule.msg, text: line.trim() });
                }
            }
        });
    }
    return violations;
}

// CLI
const isMain = import.meta.url === `file://${process.argv[1]}`;
if (isMain) {
    const root = process.argv[2] || process.cwd();
    const violations = scan(root);
    if (violations.length === 0) {
        console.log('✓ prod-safety: keine verbotenen Muster gefunden (Prod-Netz geschützt).');
        process.exit(0);
    }
    console.error(`✗ prod-safety: ${violations.length} Verstoß/Verstöße — könnten ein bestehendes Produktivsystem erreichen:\n`);
    for (const v of violations) {
        console.error(`  ${v.file}:${v.line}  [${v.rule}]`);
        console.error(`    ${v.msg}`);
        console.error(`    > ${v.text}`);
    }
    process.exit(1);
}
