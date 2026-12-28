// Measure serial, asynchronous verification. Decode inputs and import each
// trusted public key once, before the warmup. No CLI, socket, signing or disk I/O
// inside the timed batches.
'use strict';
const assert = require('node:assert/strict');
const { mlDsa65 } = require('./channel_host.cjs');
const vectors = [require('./ml-dsa-65-public.json'), require('./ml-dsa-65-case43.json')];
const quick = process.argv[2] === '--check';
const batch = quick ? 1 : 200;
const rounds = quick ? 1 : 15;

async function main() {
  const cases = vectors.flatMap(vector => {
    const [key, context, message, signature] = ['pk', 'context', 'message', 'signature']
      .map(k => Buffer.from(vector[k], 'hex'));
    assert.equal(message.length, vector.tcId === 32 ? 1 : 2196);
    const verify = mlDsa65(key, context);
    const other = Buffer.from(message);
    other[0] ^= 1;
    return [
      { data: message, expected: true, signature, verify },
      { data: other, expected: false, signature, verify },
    ];
  });
  for (let trial = 0; trial <= rounds; trial++) {
    for (let i = 0; i < cases.length; i++) {
      const { data, expected, signature, verify } = cases[(trial + i) % cases.length];
      const start = process.hrtime.bigint();
      for (let n = 0; n < batch; n++) assert.equal(await verify(data, signature), expected);
      const ns = Number((process.hrtime.bigint() - start) / BigInt(batch));
      if (trial) console.log(JSON.stringify({ case: (expected ? 'valid-' : 'invalid-') + data.length,
        trial, batch, ns, node: process.version, openssl: process.versions.openssl }));
    }
  }
}

main().catch(e => { console.error(e); process.exitCode = 1; });
