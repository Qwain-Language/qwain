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

  // The program would send before reaching the invalid statement. Even a
  // successful exit in an unvisited branch must not mask a type error.
  const invalidSource = join(temp, 'invalid.qw');
  for (const [body, reason, helper = ''] of [
    ['let a, ..middle, b = (1, 2, "x", 3)', '5 type.rest_type field 3 expected int got str'],
    ['let d, n = ({}, 1)\n\t\tlet x = d.get(n) else return Ok(())', '6 type.dict_key d expected str got int'],
    ['let x = [1]["x"]', '5 type.list_index expected int or range got str'],
    ['let xs = [1, [false][0]]', '5 type.expected int'],
    ['let rows = [[], [1], [false]]', '5 type.list_item 3 expected List[int] got List[bool]'],
    ['let x = [1].get([false][0])', '5 type.list_index expected int or range got bool'],
    ['var m = [[0]]\n\t\tm[0][true] = 3', '6 type.list_index expected int or range got bool'],
    ['let x = -[true][0]', '5 type.expected int'],
    ['let xs = if true: [1] else: [false]', '5 type.branch List[int] vs List[bool]'],
    ['let a, b = (1, 2, 3)', '5 pattern.arity'],
    ['let a, b = Some((1, 2, 3)) else return Ok(())', '5 pattern.arity'],
    ['let i = 1\n\t\tlet x = (1, false)[i]', '6 type.tuple_index'],
    ['for a, b in 0..0:\n\t\t\treturn Ok(())', '5 loop.arity expected 1 got 2'],
    ['for k in {}:\n\t\t\treturn Ok(())', '5 loop.arity expected 2 got 1'],
    ["let d = {for i, j in [1]: last 'key' => i}", '5 loop.arity expected 1 got 2'],
    ['let x: int\n\t\t\tmatch 1:\n\t\t\t\t0 => 2', '6 match.else'],
    ['let x: int\n\t\t\tmatch true:\n\t\t\t\ttrue => 1\n\t\t\t\tfalse if true => 0', '6 match.missing false'],
    ['let x: int\n\t\t\tif true:\n\t\t\t\t1', '6 if.missing_else'],
    ['let x = 1 == Some(1)', '5 type.comparison int == Option[int]'],
    ['let x = 1 == [1]', '5 type.comparison int == List[int]'],
    ['let x = [1] == 1', '5 type.comparison List[int] == int'],
    ['let x = 1 == (1, 1)', '5 type.comparison int == (int, int)'],
    ['let x = [1] == [] == [false]', '5 type.comparison List[int] == List[bool]'],
    ['let x = {} == []', '5 type.comparison {} == []'],
    ['let x = 1 in (1, 2)', '5 type.membership expected a collection, got (int, int)'],
    ['var data = []\n\t\tlet ok = data == ["x"]\n\t\tdata.push!(1)', '6 type.comparison List[int] == List[str]'],
    ['let x = Some(1) != 1', '5 type.comparison Option[int] != int'],
    ['let x = Ok(1) >= Ok(2)', '5 type.comparison'],
    ['let x = Err(4) else return', '5 type.propagation'],
    ['let x = Ok(1) else false', '5 type.expected int'],
    ['var reply = Ok(1)\n\t\treply = Err("late")', '6 type.result_annotation reply'],
    ['let x: int\n\t\t\twhile false:\n\t\t\t\tbreak true\n\t\t\telse: 1', '7 type.expected int'],
    ['let x: int\n\t\t\tmatch 1:\n\t\t\t\t1 => 2\n\t\t\t\telse:\n\t\t\t\t\tlet y = 0', '9 block.missing_value'],
    ['let x = choose(1)', '7 return.missing choose',
      'fn choose(n: int) -> int:\n\tif n > 0:\n\t\treturn n'],
    ['let x = fill(pack())',
      '5 contract.incompatible pack (L7) returns int where result == 10 but fill (L9) requires n: int where n > 10',
      'fn pack() -> int where result == 10:\n\treturn 10\nfn fill(n: int) -> int where n > 10:\n\treturn n'],
  ]) {
    for (const take of ['true', 'false']) {
      fs.writeFileSync(invalidSource, [
        'fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:',
        '\tlet data = runtime.channel.receive() else return',
        '\tlet sent = runtime.channel.send(data) else return',
        '\tif ' + take + ':',
        '\t\t' + body,
        '\treturn Ok(())',
        helper,
      ].join('\n'));
      for (const mode of [[], ['--typed']]) {
        const check = spawnSync(cli, ['host', invalidSource, ...mode, '--channel-read', '--channel-write'],
          { input: Buffer.alloc(0), timeout: 5000 });
        assert.equal(check.status, 2);
        assert.equal(check.stdout.length, 0);
        assert.equal(check.stderr.toString().trim(), reason);
      }
    }
  }

  // A late refusal cannot retract a live send. The comparison adapter
  // must defer that same send and replay reads without touching the parent.
  const late = join(temp, 'late.qw');
  fs.writeFileSync(late, [
    'fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:',
    '\tlet data = runtime.channel.receive() else return',
    '\tlet pair = ({}, data)',
    '\tlet _, payload = pair',
    '\tlet sent = runtime.channel.send(payload) else return',
    '\treturn Err("late")',
  ].join('\n'));
  let observed = 0;
  const input = { cli, source: late, refusalLine: true, receive() { observed++; return message; } };
  for (const typed of [false, true]) {
    const sent = [];
    const result = await run({ ...input, typed, send(frame) { sent.push(frame); } });
    assert.equal(result.code, 1);
    assert.equal(result.refusalLine, 6);
    assert.deepEqual(sent, [message]);
    assert.equal(observed, 1);
    observed = 0;
  }
  const replay = await compare({ ...input, allowWrite: true });
  assert.equal(observed, 1);
  assert.equal(replay.code, 1);
  assert.deepEqual(replay.output, []);
  assert.deepEqual(replay.budget, replay.typedBudget);

  // Two roles share a pure rule. Only the receiver gets a verifier.
  fs.writeFileSync(join(temp, 'qwain.toml'), [
    '[project]', "entry = 'sender.qw'", "modules = ['shared.qw']",
    '[entries]', "receiver = 'receiver.qw'",
  ].join('\n'));
  fs.writeFileSync(join(temp, 'shared.qw'), [
    'pub fn allowed(data: Bytes) -> bool:',
    '\treturn data != "".bytes()',
  ].join('\n'));
  const checkFrame = [
    '\tlet message = runtime.channel.receive() else return',
    '\tif not allowed(message):',
    '\t\treturn Err("private reason")',
  ].join('\n');
  fs.writeFileSync(join(temp, 'sender.qw'), [
    'import shared.allowed',
    'fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:',
    checkFrame,
    '\treturn runtime.channel.send(message)',
  ].join('\n'));
  const receiver = 'import shared.allowed\n' + fs.readFileSync(source, 'utf8')
    .replace('\tlet message = runtime.channel.receive() else return', checkFrame);
  fs.writeFileSync(join(temp, 'receiver.qw'), receiver);
  const roles = { cli, source: temp, allowWrite: true, refusalLine: true };
  for (const entry of ['', '../receiver', '--typed', 1]) {
    await assert.rejects(compare({ ...roles, entry }), /host.options/);
  }
  await assert.rejects(run({ ...roles, refusalLine: 'false' }), /host.options/);
  let liveReads = 0;
  const sender = { ...roles, entry: 'default', receive: () => { liveReads++; return message; } };
  const sent = await compare(sender);
  assert.deepEqual(sent.output, [message]);
  assert.equal(liveReads, 1);
  assert.equal(sent.budget.verification_calls, 0);
  assert.ok(!('refusalLine' in sent));
  await assert.rejects(compare({ ...sender, entry: 'receiver' }), /host.execution/);
  assert.equal(liveReads, 1);
  const received = await compare({ ...roles, entry: 'receiver', receive: again(), verifier });
  assert.deepEqual(received.output, [message]);
  assert.equal(received.budget.verification_calls, 1);
  const refused = await compare({ ...sender, receive: () => Buffer.alloc(0) });
  assert.equal(refused.code, 1);
  assert.equal(refused.refusalLine, 5);
  assert.deepEqual(refused.output, []);
  assert.deepEqual(refused.budget, refused.typedBudget);
  const invalid = await compare({ ...roles, entry: 'receiver', receive: again(), verifier: () => false });
  assert.equal(invalid.refusalLine, receiver.split('\n').findIndex(line => line.includes('return Err("Invalid signature")')) + 1);
  assert.deepEqual(invalid.output, []);
  assert.ok(!('refusalLine' in bad));

  // A changed file can move the refusal without changing the transcript.
  await assert.rejects(compare({ ...sender, receive() {
    const path = join(temp, 'sender.qw');
    fs.writeFileSync(path, '\n' + fs.readFileSync(path, 'utf8'));
    return Buffer.alloc(0);
  } }), /host.disagreement/);

  // Three setup frames leave room for six complete read/ack pairs.
  // Stop before taking ownership of the next item.
  const batch = join(temp, 'batch.qw');
  fs.writeFileSync(batch, [
    'fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:',
    '\tlet id = runtime.channel.receive() else return',
    '\tlet header = runtime.channel.receive() else return',
    '\tlet ready = runtime.channel.send(id) else return',
    '\twhile runtime.channel.remaining() >= 2:',
    '\t\tlet item = runtime.channel.receive() else return',
    '\t\tlet ack = runtime.channel.send(item) else return',
    '\treturn Ok(())',
  ].join('\n'));
  const pending = Array.from({ length: 9 }, (_, i) => Buffer.from([i]));
  const resultBatch = await compare({
    cli, source: batch, allowWrite: true, receive: () => pending.shift(),
  });
  assert.equal(resultBatch.code, 0);
  assert.deepEqual(resultBatch.output.map(data => data[0]), [0, 2, 3, 4, 5, 6, 7]);
  assert.deepEqual(pending, [Buffer.from([8])]);
  assert.equal(resultBatch.budget.channel_reads, 8);
  assert.equal(resultBatch.budget.channel_writes, 7);
  assert.deepEqual(resultBatch.budget, resultBatch.typedBudget);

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
  console.log('ML-DSA-65, roles, refusal lines, batch limits, denial, replay, fragmentation, limits, timeout and two local Qwain processes passed.');
}

const tmp = fs.mkdtempSync(join(os.tmpdir(), 'qwain-host-'));
check(tmp).finally(() => fs.rmSync(tmp, { recursive: true, force: true }))
  .catch(e => { console.error(e); process.exitCode = 1; });
