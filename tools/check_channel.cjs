// Offline integration check. The NIST verification vector contains no secret material.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const { join, resolve } = require('node:path');
const { Readable } = require('node:stream');
const { spawnSync } = require('node:child_process');
const { run, compare, mlDsa65, frames } = require('./channel_host.cjs');
const vector = require('./ml-dsa-65-public.json');
const cli = resolve(process.argv[2]);
const source = resolve(__dirname, '../examples/signed.qw');
const [pk, context, message, signature] = ['pk', 'context', 'message', 'signature']
  .map(k => Buffer.from(vector[k], 'hex'));
const verifier = mlDsa65(pk, context);
const wire = data => {
  const size = Buffer.alloc(4);
  size.writeUInt32BE(data.length);
  return Buffer.concat([size, data]);
};

async function check(temp) {
  const packet = Buffer.concat([wire(message), wire(signature)]);
  const read = frames(Readable.from([packet.subarray(0, 1), packet.subarray(1, 6), packet.subarray(6)]));
  let reads = 0, checks = 0;
  const result = await compare({
    cli, source, allowWrite: true,
    receive: signal => { reads++; return read(signal); },
    verifier: (data, sig) => { checks++; return verifier(data, sig); },
  });
  assert.equal(result.code, 0);
  assert.deepEqual(result.output, [message]);
  assert.deepEqual(result.budget, result.typedBudget);
  assert.equal(reads, 2);
  assert.equal(checks, 1);
  assert.equal(result.budget.verification_calls, 1);
  assert.equal(result.budget.verification_bytes, message.length + signature.length);
  assert.equal(result.budget.channel_bytes, 2 * message.length + signature.length);
  const again = () => frames(Readable.from([packet]));
  await assert.rejects(compare({ cli, source, allowWrite: 'false' }), /host.options/);
  const bad = await compare({ cli, source, allowWrite: true, receive: again(), verifier: mlDsa65(pk, Buffer.alloc(0)) });
  assert.equal(bad.code, 1);
  assert.deepEqual(bad.output, []);
  assert.equal(bad.budget.channel_writes ?? 0, 0);
  assert.throws(() => mlDsa65(pk.subarray(1), context), /key_or_context/);
  assert.throws(() => mlDsa65(pk, Buffer.alloc(256)), /key_or_context/);
  let emitted = 0;
  for (const typed of [false, true]) {
    const opts = { cli, source, typed, receive: again(), verifier, send() { emitted++; } };
    await assert.rejects(run({ ...opts, verifier() { throw Error('internal'); } }), /crypto.provider/);
    await assert.rejects(run({ ...opts, receive: frames(Readable.from([packet.subarray(0, 6)])) }), /channel.closed/);
    await assert.rejects(run({ ...opts, receive: frames(Readable.from([Buffer.from([0, 1, 0, 1])])) }), /channel.length/);
    await assert.rejects(run({ ...opts, receive: again(), send: undefined }), /host.execution/);
    const wrongSize = await run({ ...opts, receive: () => Buffer.alloc(0) });
    assert.equal(wrongSize.code, 1);
    assert.equal(wrongSize.budget.verification_calls, 0);
    const denied = spawnSync(cli, ['run', source, ...(typed ? ['--typed'] : [])], { encoding: 'utf8' });
    assert.equal(denied.status, 1);
    assert.match(denied.stderr, /effect.host_denied/);
    assert.equal(denied.stdout, '');
  }
  assert.equal(emitted, 0);

  const echo = join(temp, 'echo.qw');
  fs.writeFileSync(echo, [
    'fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:',
    '\tlet bytes = runtime.channel.receive() else return',
    '\treturn runtime.channel.send(bytes)',
  ].join('\n'));
  const all = Buffer.alloc(65536);
  for (let i = 0; i < all.length; i++) all[i] = i & 255;
  for (const bytes of [Buffer.alloc(0), all]) {
    const reply = await compare({ cli, source: echo, receive: () => bytes, allowWrite: true });
    assert.deepEqual(reply.output, [bytes]);
    assert.deepEqual(reply.typedBudget, reply.budget);
  }
  // Two real child processes, one delivery, and no open ports.
  const link = require('node:stream').duplexPair();
  const take = frames(link[1]);
  const seen = [];
  try {
    await Promise.all([
      run({ cli, source: echo, receive: () => all,
        send: data => new Promise((ok, fail) => link[0].write(wire(data), e => e ? fail(e) : ok())) }),
      run({ cli, source: echo, typed: true, receive: take, send: data => seen.push(data) }),
    ]);
    assert.deepEqual(seen, [all]);
  } finally {
    for (const port of link) port.destroy();
  }
  await assert.rejects(run({ cli, source: echo, receive: () => new Promise(() => {}), send() {}, timeoutMs: 200 }), /host.timeout/);
  for (const input of [Buffer.from('QA1'), Buffer.from('XX1\0\0\0\0\0'), Buffer.from([81, 65, 49, 0, 0, 1, 0, 1])]) {
    const fail = spawnSync(cli, ['host', echo, '--channel-read', '--channel-write'], { input, timeout: 5000 });
    assert.equal(fail.status, 1);
    assert.deepEqual(fail.stdout, Buffer.from('QH1R\0\0\0\0'));
    assert.equal(fail.stderr.length, 0);
  }
  console.log('ML-DSA-65, denial, replay, fragmentation, limits, timeout and two local Qwain processes passed.');
}

const tmp = fs.mkdtempSync(join(os.tmpdir(), 'qwain-host-'));
check(tmp).finally(() => fs.rmSync(tmp, { recursive: true, force: true }))
  .catch(e => { console.error(e); process.exitCode = 1; });
