// iob-adapter-core-dds — der Strategy-Hook aus dem Common-Libs-Konzept.
//
// adapter-core spricht ~10 Methoden gegen den Bus. Diese Schicht kapselt sie
// hinter einem austauschbaren Transport: heute RESP (ioredis, unveraendert),
// spaeter der native zeroDDS-Pfad (zerodds-ts-node, NAPI). Capability-Flag pro
// Instanz (legacy | native-dds-aware) waehlt den Transport — KEIN Adapter sieht
// jemals ein Topic/QoS/Cert. Rollback = Flag, kein Code-Deploy.
//
// Der RESP-Client wird injiziert (kein harte ioredis-Abhaengigkeit dieser Lib).

/** RESP-Transport (Default/Legacy): nutzt den vorhandenen ioredis-Pfad. */
export class RespTransport {
    /** @param redis ein verbundener ioredis-Client */
    constructor(redis) {
        this.redis = redis;
        this.backend = 'resp';
    }
    async setState(id, state) {
        const payload = JSON.stringify(state);
        await this.redis.set('io.' + id, payload);
        await this.redis.publish('io.' + id, payload); // stateChange-Notify
    }
    async getState(id) {
        const v = await this.redis.get('io.' + id);
        return v ? JSON.parse(v) : null;
    }
    async setObject(id, obj) {
        await this.redis.set('cfg.o.' + id, JSON.stringify(obj));
    }
    async getObject(id) {
        const v = await this.redis.get('cfg.o.' + id);
        return v ? JSON.parse(v) : null;
    }
    async sendTo(instance, command, message) {
        await this.redis.publish(
            'messagebox.system.adapter.' + instance,
            JSON.stringify({ command, message, from: 'system.adapter.acdds.0' }),
        );
    }
}

/** Nativer DDS-Transport: identische API, aber in-process ueber @zerodds/node
 * (koffi-FFI auf libzerodds) statt RESP. `deps.zerodds` = das @zerodds/node-Modul
 * ({ Runtime, Writer, Reader }), `deps.domain` (Default 142).
 *
 * Status: die Kette ist machbar (libzerodds.dylib gebaut, koffi laedt sie,
 * @zerodds/node baut auf darwin-arm64). Aktuell blockiert ein FFI-Signatur-Bug im
 * Upstream-Binding @zerodds/node (`Unexpected Object value, expected void **`) den
 * echten Call — zu fixen in zeroDDS (crates/ts-node), nicht hier. Bis dahin ist der
 * working native Pfad das Rust-`dds-live`-Backend (DdsStore, multi-host verifiziert). */
export class NativeDdsTransport {
    constructor(deps = {}) {
        const z = deps.zerodds;
        if (!z || typeof z.Runtime !== 'function') {
            throw new Error(
                'NativeDdsTransport: @zerodds/node nicht bereitgestellt. ' +
                    'Build: cargo build --release -p zerodds-c-api && (cd crates/ts-node && npm run build). ' +
                    'Hinweis: Upstream-FFI-Bug im Binding offen (siehe Findings P4).',
            );
        }
        this.rt = new z.Runtime(deps.domain ?? 142);
        this.z = z;
        this.writers = new Map();
        this.backend = 'dds-native';
    }
    _writer(topic) {
        let w = this.writers.get(topic);
        if (!w) {
            w = new this.z.Writer(this.rt, topic, 'zerodds::RawBytes', true);
            this.writers.set(topic, w);
        }
        return w;
    }
    async setState(id, state) {
        this._writer('io.' + id).write(new TextEncoder().encode(JSON.stringify(state)));
    }
    async setObject(id, obj) {
        this._writer('cfg.o.' + id).write(new TextEncoder().encode(JSON.stringify(obj)));
    }
}

/**
 * Strategy-Hook: waehlt den Transport nach Capability-Flag.
 * @param capability 'legacy' (RESP, Default) | 'native-dds-aware' (DDS)
 * @param deps { redis }
 */
export function createTransport(capability, deps = {}) {
    if (capability === 'native-dds-aware') {
        return new NativeDdsTransport(deps);
    }
    return new RespTransport(deps.redis);
}
