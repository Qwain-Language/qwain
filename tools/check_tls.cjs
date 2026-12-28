// Local integration exercise. All addresses are loopback and keys stay in memory.
'use strict';
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { once } = require('node:events');
const { join, resolve } = require('node:path');
const tls = require('node:tls');
const net = require('node:net');
const { acceptOnce, sendOnce } = require('./channel_tls.cjs');
const { frames, mlDsa65 } = require('./channel_host.cjs');
const vector = require('./ml-dsa-65-public.json');
const cli = resolve(process.argv[2]);
const address = '127.0.0.1';
const [key, context, message, signature] = ['pk', 'context', 'message', 'signature']
  .map(k => Buffer.from(vector[k], 'hex'));

function identity(ip = address) {
  const result = spawnSync('openssl', [
    'req', '-new', '-x509', '-days', '1', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
    '-noenc', '-keyout', '-', '-subj', '/CN=localhost', '-addext', 'subjectAltName=IP:' + ip,
  ], { timeout: 10000, windowsHide: true });
  const split = result.stdout?.indexOf('-----BEGIN CERTIFICATE-----');
  if (result.status !== 0 || !(split > 0)) throw Error('This test requires OpenSSL 3 on PATH.');
  return { cert: result.stdout.subarray(split), key: result.stdout.subarray(0, split) };
}

const left = identity(), right = identity();
const sender = { address, ...left, peer: right.cert };
const receiver = { address, ...right, peer: left.cert, port: 0 };
const source = join(__dirname, '../examples/forward.qw');
const sink = join(__dirname, '../examples/signed.qw');
const verify = mlDsa65(key, context);

function jobs(data = message) {
  let inputs = [data, signature];
  const calls = { reads: 0, checks: 0 };
  return {
    calls,
    tx: { cli, source, allowWrite: true, receive() { calls.reads++; return inputs.shift(); } },
    rx: { cli, source: sink, allowWrite: true, verifier(m, s) { calls.checks++; return verify(m, s); } },
  };
}

async function pair({ tx, rx }, client = sender, server = receiver) {
  const { promise, resolve, reject } = Promise.withResolvers();
  const incoming = acceptOnce(server, rx, port => resolve(sendOnce({ ...client, port }, tx)));
  incoming.catch(reject);
  return Promise.allSettled([promise, incoming]);
}

async function signed(data, accepted) {
  const j = jobs(data);
  const responses = await pair(j);
  for (const r of responses) if (r.status === 'rejected') throw r.reason;
  const [a, b] = responses.map(r => r.value);
  assert.deepEqual(a, { count: 2, accepted });
  assert.equal(b.accepted, accepted);
  assert.deepEqual(b.output, accepted ? [message] : []);
  assert.deepEqual(j.calls, { reads: 2, checks: 1 });
}

async function denials() {
  const j = jobs();
  const wrong = identity('127.0.0.2');
  for (const client of [{ ...sender, address: 'localhost' }, { ...sender, address: '0.0.0.0' },
    { ...sender, address: '192.0.2.1' }, { ...sender, peer: undefined }, { ...sender, timeoutMs: 0 }]) {
    await assert.rejects(sendOnce({ ...client, port: 1 }, j.tx), /transport.options/);
  }
  await assert.rejects(sendOnce({ ...sender, port: 1 }, { ...j.tx, allowWrite: false }), /transport.options/);
  for (const [a, b] of [[{ ...sender, peer: wrong.cert }, receiver], [sender, { ...receiver, peer: wrong.cert }],
    [{ ...sender, peer: wrong.cert }, { ...receiver, ...wrong }]]) {
    const results = await pair(j, a, b);
    assert.ok(results.every(r => r.status === 'rejected'));
  }
  assert.deepEqual(j.calls, { reads: 0, checks: 0 });
  const denied = await pair({ ...j, rx: { ...j.rx, allowWrite: false } });
  assert.equal(denied[0].reason?.message, 'transport.unconfirmed');
  assert.equal(denied[1].status, 'rejected');
  assert.equal(j.calls.checks, 0);
}

async function cancellation() {
  const j = jobs();
  const controller = new AbortController();
  const endpoint = { ...receiver, signal: controller.signal };
  await assert.rejects(acceptOnce(endpoint, j.rx, () => controller.abort()), /transport.cancelled/);
  await assert.rejects(acceptOnce(endpoint, j.rx), /transport.cancelled/);
  let raw;
  try {
    await assert.rejects(acceptOnce({ ...receiver, timeoutMs: 250 }, j.rx, port => {
      raw = net.connect(port, address);
      raw.on('error', () => {});
    }), /transport.timeout/);
  } finally { raw?.destroy(); }

  const stop = new AbortController();
  let cancelled = 0;
  j.tx.receive = signal => new Promise(resolve => {
    signal.addEventListener('abort', () => { cancelled++; resolve(message); }, { once: true });
    stop.abort();
  });
  const [out, input] = await pair(j, { ...sender, signal: stop.signal });
  assert.equal(out.reason?.message, 'transport.cancelled');
  assert.equal(input.status, 'rejected');
  assert.equal(cancelled, 1);
  assert.equal(j.calls.checks, 0);
}

// A genuine TLS peer consumes the complete batch and closes without a receipt.
async function lostReceipt() {
  const server = tls.createServer({ ...right, ca: left.cert, requestCert: true, rejectUnauthorized: true,
    minVersion: 'TLSv1.3', ALPNProtocols: ['qwain-batch/1'] });
  const j = jobs();
  let connections = 0;
  server.on('connection', () => connections++);
  const control = AbortSignal.timeout(5000);
  try {
    server.listen(0, address);
    await once(server, 'listening', { signal: control });
    const connected = once(server, 'secureConnection', { signal: control });
    const check = assert.rejects(sendOnce({ ...sender, port: server.address().port }, j.tx), /transport.unconfirmed/);
    const [socket] = await connected;
    try {
      socket.write(Buffer.from([0, 0, 0, 1, 82]));
      const read = frames(socket);
      assert.deepEqual(await read(control), Buffer.from([2]));
      assert.deepEqual(await read(control), message);
      assert.deepEqual(await read(control), signature);
    } finally { socket.destroy(); }
    await check;
    assert.equal(connections, 1);
    assert.equal(j.calls.reads, 2);
  } finally { server.close(); }
}

async function malformed() {
  const j = jobs();
  // Each test owns a fresh listener. Never connect these bytes to the CLI.
  for (const bytes of [
    [0, 0, 0, 1, 0], [0, 0, 0, 1, 17], // Bad count.
    [0, 0, 0, 1, 2, 0, 1, 0, 1],       // 65,537-byte message.
    [0, 0, 0, 1, 2, 0, 0, 0, 6, 8],    // Truncated message.
  ]) {
    const { promise, resolve, reject } = Promise.withResolvers();
    const result = acceptOnce(receiver, j.rx, resolve);
    result.catch(reject);
    const socket = tls.connect({ host: address, port: await promise, ...left,
      ca: right.cert, minVersion: 'TLSv1.3', ALPNProtocols: ['qwain-batch/1'] });
    socket.on('error', () => {});
    const failure = assert.rejects(result, /transport\.(count|failed|closed)/);
    try {
      const read = frames(socket);
      assert.deepEqual(await read(AbortSignal.timeout(3000)), Buffer.from([82]));
      socket.write(Buffer.from(bytes.slice(0, 2)));
      socket.end(Buffer.from(bytes.slice(2)));
      await failure;
    } finally { socket.destroy(); }
  }
  assert.equal(j.calls.checks, 0);
}

async function main() {
  await signed(message, true);
  await signed(Buffer.from('different message'), false);
  await signed(Buffer.alloc(65536), false);
  console.log('One signed message accepted. Two other batches rejected without output.');
  await denials();
  await malformed();
  await cancellation();
  await lostReceipt();
  console.log('Mutual TLS, peer checks, cancellation, deadline and lost receipt passed on loopback.');
}
main().catch(e => { console.error(e); process.exitCode = 1; });
