// Test only ephemeral identities, a private scratch database and loopback.
'use strict';
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { generateKeyPairSync, sign, randomBytes } = require('node:crypto');
const { once } = require('node:events');
const { mkdtempSync, rmSync, readFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join, resolve } = require('node:path');
const { DatabaseSync } = require('node:sqlite');
const tls = require('node:tls');
const { identity } = require('./test_identity.cjs');
const { frames, mlDsa65, MAX, MAX_BLOCK } = require('./channel_host.cjs');
const { createLedger, applyBlock, digest } = require('./block_host.cjs');
const { sendBlock, acceptBlock } = require('./channel_tls.cjs');
const cli = resolve(process.argv[2]);
const source = join(__dirname, '../examples/block.qw');
const address = '127.0.0.1';
const context = Buffer.from('exercise/block/1');

function head(database) {
  const db = new DatabaseSync(database, { readOnly: true });
  try {
    const row = db.prepare('SELECT position, state FROM head').get();
    assert.equal(db.prepare('SELECT count(*) AS n FROM applied').get().n, row.position);
    return [row.position, Buffer.from(row.state).toString()];
  } finally { db.close(); }
}

function signed(privateKey, message) {
  return { message, signature: sign(null, message, { key: privateKey, context }) };
}

async function pair(sender, receiver, job, data) {
  const client = Promise.withResolvers();
  const server = acceptBlock(receiver, job, port => client.resolve(sendBlock({ ...sender, port }, data)));
  server.catch(client.reject);
  const [a, b] = await Promise.all([client.promise, server]);
  assert.deepEqual(a, b);
  return a;
}

function frame(data) {
  const size = Buffer.alloc(4);
  size.writeUInt32BE(data.length);
  return Buffer.concat([size, data]);
}

function length(n) {
  const size = Buffer.alloc(4);
  size.writeUInt32BE(n);
  return frame(size);
}

async function malformed(sender, receiver, job) {
  for (const payload of [length(0), length(MAX_BLOCK + 1),
    Buffer.concat([length(MAX + 1), frame(Buffer.alloc(MAX - 1))]),
    Buffer.concat([length(1), frame(Buffer.of(5)), frame(Buffer.alloc(3308))]),
    Buffer.concat([length(MAX + 1), frame(Buffer.alloc(MAX))])]) {
    const ready = Promise.withResolvers();
    const result = acceptBlock(receiver, job, ready.resolve);
    result.catch(ready.reject);
    const socket = tls.connect({ ...sender, host: address, ca: receiver.cert, port: await ready.promise,
      minVersion: 'TLSv1.3', ALPNProtocols: ['qwain-block/1'] });
    socket.on('error', () => {});
    const failure = assert.rejects(result, /transport\.(protocol|closed|failed)/);
    try {
      assert.deepEqual(await frames(socket)(AbortSignal.timeout(5000)), Buffer.from('R'));
      socket.end(payload);
      await failure;
    } finally { socket.destroy(); }
  }
  const ready = Promise.withResolvers();
  const result = acceptBlock(receiver, job, ready.resolve);
  result.catch(ready.reject);
  const socket = tls.connect({ ...sender, host: address, ca: receiver.cert, port: await ready.promise,
    minVersion: 'TLSv1.3', ALPNProtocols: ['qwain-batch/1'] });
  socket.on('error', () => {});
  try { await assert.rejects(result, /transport.peer/); } finally { socket.destroy(); }
}

// This peer applies the real transaction but loses its reply. A fresh process
// must see the old position and state, even with no working child executable.
async function lost(sender, receiver, job, data) {
  const server = tls.createServer({ ...receiver, ca: sender.cert, requestCert: true,
    rejectUnauthorized: true, minVersion: 'TLSv1.3', ALPNProtocols: ['qwain-block/1'] });
  const signal = AbortSignal.timeout(10000);
  try {
    server.listen(0, address);
    await once(server, 'listening', { signal });
    const connected = once(server, 'secureConnection', { signal });
    const pending = assert.rejects(sendBlock({ ...sender, port: server.address().port }, data),
      /transport.unconfirmed/);
    const [socket] = await connected;
    try {
      socket.write(frame(Buffer.from('R')));
      const read = frames(socket);
      assert.equal((await read(signal)).readUInt32BE(), data.message.length);
      const message = await read(signal);
      const signature = await read(signal);
      assert.equal((await applyBlock(job, { message, signature })).duplicate, false);
    } finally { socket.destroy(); }
    await pending;
  } finally { server.close(); }
  const child = spawnSync(process.execPath, [__filename, cli, job.database], {
    input: Buffer.concat([job.publicKey, data.signature, data.message]), timeout: 15000, windowsHide: true,
  });
  assert.equal(child.status, 0, child.stderr?.toString());
}

async function races(job, a, b) {
  for (const same of [true, false]) {
    const database = job.database + (same ? '.same' : '.different');
    createLedger({ ...job, database });
    const gate = Promise.withResolvers();
    let count = 0;
    async function validate() {
      if (++count === 2) gate.resolve();
      await gate.promise;
      return true;
    }
    const replies = await Promise.all([a, same ? a : b].map(data =>
      applyBlock({ ...job, database, validate }, data)));
    assert.equal(replies.filter(x => x.accepted && !x.duplicate).length, 1);
    assert.equal(replies.filter(x => x.duplicate).length, same ? 1 : 0);
    const winner = replies.findIndex(x => x.accepted && !x.duplicate);
    assert.deepEqual(head(database), [1, String((same || !winner ? a : b).message.length)]);
  }
}

async function exercise(database) {
  const { publicKey, privateKey } = generateKeyPairSync('ml-dsa-65');
  const raw = publicKey.export({ format: 'der', type: 'spki' }).subarray(-1952);
  const job = { cli, source, publicKey: raw, database, context, capacity: 4 };
  const make = msg => signed(privateKey, msg);
  const left = identity(), right = identity();
  const sender = { ...left, address, peer: right.cert };
  const receiver = { ...right, address, peer: left.cert, port: 0 };
  const exchange = (data, options = job) => pair(sender, receiver, options, data);
  createLedger(job);
  assert.throws(() => createLedger(job), /EEXIST/);
  const first = make(Buffer.of(0));
  const large = make(randomBytes(MAX_BLOCK));
  const oversize = { ...first, message: Buffer.alloc(MAX_BLOCK + 1) };
  await assert.rejects(sendBlock(sender, oversize), /block.length/);
  await assert.rejects(applyBlock(job, oversize), /block.length/);
  await assert.rejects(mlDsa65(raw, context)(large.message, large.signature), /host.length/);
  await malformed(sender, receiver, job);
  let calls = 0;
  for (const offset of [0, MAX, MAX_BLOCK - 1]) {
    const message = Buffer.from(large.message);
    message[offset] ^= 1;
    assert.deepEqual(await exchange({ ...large, message }, { ...job, validate() { calls++; } }),
      { accepted: false });
  }
  const reordered = Buffer.concat([large.message.subarray(MAX, 2 * MAX),
    large.message.subarray(0, MAX), large.message.subarray(2 * MAX)]);
  assert.deepEqual(await exchange({ ...large, message: reordered }), { accepted: false });
  assert.equal(calls, 0);
  assert.deepEqual(await exchange(first, { ...job, validate: () => false }), { accepted: false });
  assert.deepEqual(await exchange(first, { ...job, context: Buffer.from('other') }), { accepted: false });
  assert.deepEqual(await exchange(first, { ...job, source: join(__dirname, '../examples/forward.qw') }),
    { accepted: false });
  const cancel = new AbortController();
  await assert.rejects(applyBlock({ ...job, validate() { cancel.abort(); return true; } },
    first, { signal: cancel.signal }), /cancelled|aborted/);
  assert.deepEqual(head(database), [0, '']);
  await assert.rejects(applyBlock({ ...job, validate: () => new Promise(() => {}) },
    first, { timeoutMs: 100 }), /cancelled|aborted/);
  const local = new DatabaseSync(database);
  try {
    local.exec("CREATE TRIGGER stop BEFORE UPDATE ON head BEGIN SELECT RAISE(ABORT, 'inject'); END");
    await assert.rejects(applyBlock(job, first), /inject/);
    local.exec('DROP TRIGGER stop');
  } finally { local.close(); }
  assert.deepEqual(head(database), [0, '']);
  await lost(sender, receiver, job, first);
  const again = await exchange(make(first.message));
  assert.deepEqual(again, { accepted: true, duplicate: true, position: 1, id: digest(first.message) });
  assert.deepEqual(await exchange({ message: first.message, signature: large.signature }), { accepted: false });
  const alt = Buffer.from('exercise/block/2');
  const validElsewhere = sign(null, first.message, { key: privateKey, context: alt });
  await assert.rejects(applyBlock({ ...job, context: alt }, { ...first, signature: validElsewhere }),
    /block.policy/);
  const exact = make(randomBytes(MAX));
  const plus = make(randomBytes(MAX + 1));
  let total = 1, position = 1;
  for (const data of [exact, plus, large]) {
    assert.deepEqual(await exchange(data), { accepted: true, duplicate: false,
      id: digest(data.message), position: ++position });
    total += data.message.length;
    assert.deepEqual(head(database), [position, String(total)]);
  }
  assert.deepEqual(await exchange(make(Buffer.of(1))), { accepted: false });
  assert.deepEqual(await exchange(first), again);
  assert.deepEqual(head(database), [position, String(total)]);
  await races(job, first, plus);
  console.log('Verified 1, 65536, 65537 and 614400 bytes. Invalid or incomplete blocks left no checkpoint.');
  console.log('Lost receipt, restart, duplicate signatures, concurrent writers and capacity passed.');
}

async function main() {
  if (process.argv[3]) {
    const input = readFileSync(0);
    const data = { signature: input.subarray(1952, 5261), message: input.subarray(5261) };
    const job = { database: process.argv[3], cli: cli + '.absent', source, context, publicKey: input.subarray(0, 1952) };
    assert.deepEqual(await applyBlock(job, data), { accepted: true, duplicate: true,
      position: 1, id: digest(data.message) });
    return;
  }
  const dir = mkdtempSync(join(tmpdir(), 'qwain-blocks-'));
  try { await exercise(join(dir, 'ledger.sqlite')); } finally { rmSync(dir, { recursive: true }); }
}
main().catch(e => { console.error(e); process.exitCode = 1; });
