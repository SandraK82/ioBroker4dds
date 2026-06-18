// iob-bridge — eine VEREINHEITLICHTE Schnittstellen-Bridge vor dem Substrat
// (D-Interface-Archetyp). Heute fährt jeder Interface-Adapter (web/simple-api/ws)
// seinen eigenen Server mit eigener Auth. Diese Bridge frontet den Bus EINMAL mit
// gemeinsamem Auth-Hook — der Kern des `iob-bridge-sdk` aus dem Common-Libs-Konzept.
//
// Hier: simple-api-Stil über node:http (keine Deps). Die zeroDDS-Produktions-
// Bridges (WS/MQTT/CoAP/gRPC, TLS 1.3, JWT/mTLS) sind der schwere Pfad (Strategie).
// Der RESP-Client wird injiziert (Bridge-Lib bleibt dep-frei).
import http from 'node:http';
import https from 'node:https';
import crypto from 'node:crypto';

/** Verifiziert ein HS256-JWT (Signatur + exp). Liefert das Payload oder null. */
function verifyJwt(jwt, secret) {
    const parts = (jwt || '').split('.');
    if (parts.length !== 3) return null;
    const [h, p, sig] = parts;
    const expected = crypto.createHmac('sha256', secret).update(`${h}.${p}`).digest('base64url');
    const a = Buffer.from(sig);
    const b = Buffer.from(expected);
    if (a.length !== b.length || !crypto.timingSafeEqual(a, b)) return null;
    let payload;
    try {
        payload = JSON.parse(Buffer.from(p, 'base64url').toString());
    } catch {
        return null;
    }
    if (payload.exp && Date.now() / 1000 > payload.exp) return null;
    return payload;
}

/**
 * Vereinheitlichte Bridge vor dem Substrat — TLS + Auth-Hook (Bearer ODER JWT).
 * @param redis verbundener ioredis-Client (zum Substrat/Shim)
 * @param token optionaler statischer Bearer-Token
 * @param jwtSecret optionales HS256-Secret (Bearer-JWT mit exp; ersetzt `token`)
 * @param tls optional { cert, key } -> https statt http (TLS 1.2+/„TLS 1.3 capable")
 */
export function createBridge({ redis, token, jwtSecret, tls } = {}) {
    const authOk = req => {
        const auth = req.headers.authorization || '';
        if (jwtSecret) {
            const m = auth.match(/^Bearer (.+)$/);
            return !!(m && verifyJwt(m[1], jwtSecret));
        }
        if (token) return auth === `Bearer ${token}`;
        return true; // offen (Hobby-Profil)
    };
    const handler = async (req, res) => {
        try {
            if (!authOk(req)) {
                res.writeHead(401, { 'content-type': 'application/json' });
                return res.end(JSON.stringify({ error: 'unauthorized' }));
            }
            if (req.url === '/v1/health') {
                res.writeHead(200, { 'content-type': 'application/json' });
                return res.end(JSON.stringify({ ok: true }));
            }
            const m = req.url && req.url.match(/^\/v1\/state\/(.+)$/);
            if (!m) {
                res.writeHead(404, { 'content-type': 'application/json' });
                return res.end(JSON.stringify({ error: 'not found' }));
            }
            const id = decodeURIComponent(m[1]);
            if (req.method === 'GET') {
                const v = await redis.get('io.' + id);
                res.writeHead(200, { 'content-type': 'application/json' });
                return res.end(v || 'null');
            }
            if (req.method === 'POST') {
                let body = '';
                for await (const c of req) body += c;
                // setState = SET + PUBLISH (Notify), wie ioBroker.
                await redis.set('io.' + id, body);
                await redis.publish('io.' + id, body);
                res.writeHead(204);
                return res.end();
            }
            res.writeHead(405);
            res.end();
        } catch (e) {
            res.writeHead(500, { 'content-type': 'application/json' });
            res.end(JSON.stringify({ error: String(e?.message || e) }));
        }
    };
    return tls ? https.createServer(tls, handler) : http.createServer(handler);
}

