// Manueller Cross-Host-Pub/Sub-Check: erwartet zwei laufende dds-live-Shims auf
// 127.0.0.1:63811 (A) und :63812 (B). ioredis abonniert an B, publisht an A ->
// B muss das pmessage ueber zeroDDS bekommen. Self-terminating, klares PASS/FAIL.
import Redis from 'ioredis';

const sleep = ms => new Promise(r => setTimeout(r, ms));
const opt = port => ({ host: '127.0.0.1', port, maxRetriesPerRequest: 2, retryStrategy: () => null });

const subB = new Redis(opt(63812));
const pubA = new Redis(opt(63811));

let received = null;
subB.on('pmessage', (pattern, channel, message) => {
    if (!received) received = { pattern, channel, message };
});

await subB.psubscribe('io.system.adapter.*');
await sleep(500);

for (let i = 0; i < 50 && !received; i++) {
    await pubA.publish('io.system.adapter.hm-rpc.0.alive', JSON.stringify({ val: true, from: 'A' }));
    await sleep(100);
}

subB.disconnect();
pubA.disconnect();

if (received) {
    console.log('PASS cross-host pmessage:', JSON.stringify(received));
    process.exit(0);
} else {
    console.log('FAIL: kein cross-host pmessage empfangen');
    process.exit(1);
}
