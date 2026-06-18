// Adapter-Analyzer: extrahiert pro Adapter die Bus-API-Nutzung (was/wie er
// Systemdaten benutzt) + io-package-Merkmale, leitet Archetyp, Sicherheits-/
// Restriktions-Lage und die "bessere Implementierung statt built-in-Redis" ab.
//
// extractBusApi() ist rein/testbar (kein Netz). analyzeAdapter() holt io-package
// + Hauptquelle von GitHub.

// ---- Bus-API-Muster (ioBroker adapter-core) -------------------------------
const PATTERNS = {
    writeStates: /\b(setState|setStateAsync|setStateChanged|setForeignState)\s*\(/g,
    readStates: /\b(getState|getStateAsync|getForeignState|getForeignStates)\s*\(/g,
    subscribe: /\b(subscribeStates|subscribeForeignStates|subscribeObjects|subscribeForeignObjects)\s*\(/g,
    objectsWrite: /\b(setObject|setObjectNotExists|extendObject|setForeignObject)\s*\(/g,
    objectsRead: /\b(getObject|getObjectView|getForeignObject|getForeignObjects|getObjectList)\s*\(/g,
    messaging: /\b(sendTo|sendToHost)\s*\(|on\(\s*['"]message['"]/g,
    encryption: /\b(getEncryptedConfig|encrypt|decrypt)\s*\(/g,
    events: /on\(\s*['"](stateChange|objectChange)['"]/g,
};

/// Zählt Bus-API-Vorkommen im Quelltext. Rein, testbar.
export function extractBusApi(source) {
    const counts = {};
    for (const [k, re] of Object.entries(PATTERNS)) {
        const m = source.match(re);
        counts[k] = m ? m.length : 0;
    }
    return counts;
}

/// Leitet den Bus-Archetyp aus Metadaten + Nutzung ab (A–E aus der Taxonomie).
export function deriveArchetype(meta, api) {
    const n = meta.name;
    const t = meta.type;
    if (['history', 'sql', 'influxdb'].includes(n) || t === 'storage') return 'C-Persister';
    if (['admin', 'discovery', 'backitup', 'cloud', 'js-controller'].includes(n) || ['general', 'infrastructure'].includes(t)) return 'E-Manager';
    if (['web', 'simple-api', 'rest-api', 'ws', 'socketio', 'mqtt'].includes(n) || ['communication', 'protocols'].includes(t) || meta.onlyWWW) return 'D-Interface';
    if (t === 'logic' || meta.tier === 1) return 'B-Logic';
    // Devices/Protokolle, die viel schreiben:
    if ((api.writeStates || 0) >= (api.subscribe || 0)) return 'A-Producer';
    return 'B-Logic';
}

/// Erzeugt die qualitativen Report-Felder (deterministisch aus Archetyp/Profil).
export function assess(meta, api, archetype) {
    const cloud = meta.connectionType === 'cloud';
    const security = {
        usesEncryptedConfig: (api.encryption || 0) > 0,
        receivesMessages: !!meta.messagebox || /message/.test(JSON.stringify(api)),
        cloudConnected: cloud,
        // ioBroker heute: ACL ist Ehrensystem -> jeder Adapter hat vollen Bus-Zugriff.
        busRestriction: 'none (built-in Redis: voller Bus-Zugriff, ACL client-seitig/Ehrensystem)',
    };
    const topic = `io.${meta.name}.*`;
    const better = {
        substrate: 'zeroDDS keyed Topics + QoS statt Redis-RESP',
        leastPrivilege: `DDS-Security-Grant nur auf ${topic} (+ benötigte Fremd-Topics) statt vollem Bus`,
        encryption: security.usesEncryptedConfig ? 'Secrets via governte Topics/AES-GCM statt geteiltem Master-Secret' : 'n/a',
        transport: archetype === 'A-Producer' ? 'Shared-Memory/Binär-CDR (Same-Host) für hochfrequente States' : 'P2P-Reliable',
    };
    return { security, better };
}

const MAIN_CANDIDATES = c => [c.common?.main, 'main.js', 'build/main.js', 'build/cjs/main.js', 'src/main.ts'].filter(Boolean);

async function tryFetch(url, ms = 8000) {
    const ctrl = new AbortController();
    const t = setTimeout(() => ctrl.abort(), ms);
    try {
        const r = await fetch(url, { signal: ctrl.signal });
        if (!r.ok) return null;
        return await r.text();
    } catch {
        return null;
    } finally {
        clearTimeout(t);
    }
}

/// Vollständige Analyse eines Adapters (io-package + Hauptquelle holen).
export async function analyzeAdapter(entry) {
    const ioTxt = await tryFetch(entry.metaUrl);
    if (!ioTxt) return { name: entry.name, type: entry.type, error: 'io-package nicht erreichbar' };
    let io;
    try {
        io = JSON.parse(ioTxt);
    } catch {
        return { name: entry.name, type: entry.type, error: 'io-package nicht parsebar' };
    }
    const c = io.common || {};
    const meta = {
        name: entry.name,
        type: c.type || entry.type,
        mode: c.mode,
        connectionType: c.connectionType,
        dataSource: c.dataSource,
        tier: c.tier,
        messagebox: !!c.messagebox,
        compact: !!c.compact,
        onlyWWW: !!c.onlyWWW,
        singleton: !!c.singleton,
        dependencies: Object.keys(c.dependencies || {}).length ? c.dependencies : undefined,
    };
    const base = entry.metaUrl.replace(/io-package\.json$/, '');
    let source = null;
    for (const cand of MAIN_CANDIDATES(io)) {
        source = await tryFetch(base + cand);
        if (source) break;
    }
    const api = source ? extractBusApi(source) : null;
    const archetype = deriveArchetype(meta, api || {});
    const { security, better } = assess(meta, api || {}, archetype);
    return { ...meta, archetype, busApi: api, codeAnalyzed: !!source, security, better };
}
