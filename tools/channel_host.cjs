// Trusted parent for "qwain host". Only this process knows the verification
// policy. Never connect a remote peer to the child's control pipes.
'use strict';
const { spawn } = require('node:child_process');
const { createPublicKey, verify } = require('node:crypto');
const { once } = require('node:events');
const { isAbsolute } = require('node:path');
const { promisify } = require('node:util');

const check = promisify(verify);
const MAX = 65536;
const SIG = 3309;
const empty = Buffer.alloc(0);

const MAX_BLOCK = 614400;

function mlDsa65(publicKey, context) {
  return verifier(publicKey, context, MAX);
}

function blockVerifier(publicKey, context) {
  return verifier(publicKey, context, MAX_BLOCK);
}

function verifier(publicKey, context, limit) {
  const [major, minor] = process.versions.node.split('.').map(Number);
  if (major < 24 || (major === 24 && minor < 8)) throw Error('host.node_version');
  if (!Buffer.isBuffer(publicKey) || publicKey.length !== 1952 ||
      !Buffer.isBuffer(context) || context.length > 255) throw Error('host.key_or_context');
  // RFC 9881 SubjectPublicKeyInfo, id-ml-dsa-65 with absent parameters.
  const prefix = Buffer.from('308207b2300b0609608648016503040312038207a100', 'hex');
  const key = createPublicKey({ type: 'spki', format: 'der', key: Buffer.concat([prefix, publicKey]) });
  if (key.asymmetricKeyType !== 'ml-dsa-65') throw Error('host.key_type');
  const policy = { key, context: Buffer.from(context) };
  return async (message, signature) => {
    if (!Buffer.isBuffer(message) || message.length > limit ||
        !Buffer.isBuffer(signature) || signature.length !== SIG) throw Error('host.length');
    const result = await check(null, message, policy, signature);
    if (typeof result !== 'boolean') throw Error('host.provider');
    return result;
  };
}

// A read can split an integer or include the next frame. Allocate only after
// validating the length. The reader keeps at most one unread stream chunk.
function reader(stream) {
  const input = stream[Symbol.asyncIterator]();
  let tail = empty;
  return async function take(size, allowEnd = false) {
    const out = Buffer.alloc(size);
    for (let offset = 0; offset < size;) {
      if (!tail.length) {
        const part = await input.next();
        if (part.done && allowEnd && !offset) return null;
        if (part.done || !Buffer.isBuffer(part.value) || !part.value.length) throw Error('host.eof');
        tail = part.value;
      }
      const n = Math.min(tail.length, size - offset);
      tail.copy(out, offset, 0, n);
      tail = tail.subarray(n);
      offset += n;
    }
    return out;
  };
}

function frames(stream) {
  const take = reader(stream);
  let usable = true;
  return async signal => {
    if (!usable) throw Error('host.closed');
    usable = false;
    signal.throwIfAborted();
    const abort = () => stream.destroy();
    signal.addEventListener('abort', abort, { once: true });
    try {
      const n = (await take(4)).readUInt32BE();
      if (n > MAX) throw Error('host.length');
      const body = await take(n);
      usable = true;
      return body;
    } catch (e) {
      stream.destroy();
      throw e;
    } finally {
      signal.removeEventListener('abort', abort);
    }
  };
}

async function serve(child, { receive, send, verifier }, signal) {
  const take = reader(child.stdout);
  let messages = 0, checks = 0, failure;
  for (;;) {
    const header = await take(8, true);
    if (header === null) return failure;
    signal.throwIfAborted();
    const op = String.fromCharCode(header[3]);
    const n = header.readUInt32BE(4);
    if (failure || !header.subarray(0, 3).equals(Buffer.from('QH1')) || n > MAX ||
        (op === 'R' && n !== 0) || (op === 'V' ? ++checks : ++messages) > 16) {
      throw Error('host.protocol');
    }
    const data = await take(n);
    const signature = op === 'V' ? await take(SIG) : null;
    let status = 0, response = empty;
    signal.throwIfAborted();
    try {
      if (op === 'R' && receive) {
        const message = await receive(signal);
        if (!Buffer.isBuffer(message) || message.length > MAX) throw Error('host.length');
        response = message;
      } else if (op === 'W' && send) {
        await send(data, signal);
      } else if (op === 'V' && verifier) {
        const valid = await verifier(data, signature, signal);
        if (typeof valid !== 'boolean') throw Error('host.provider');
        response = Buffer.from([Number(valid)]);
      } else {
        throw Error('host.denied');
      }
    } catch (e) {
      status = op === 'V' ? 5 : e?.message === 'host.length' ? 4 : 2;
      failure = status === 5 ? 'crypto.provider' : status === 4 ? 'channel.length' : 'channel.closed';
    }
    signal.throwIfAborted();
    const reply = Buffer.alloc(8);
    reply.write('QA1');
    reply[3] = status;
    reply.writeUInt32BE(response.length, 4);
    await new Promise((resolve, reject) => {
      child.stdin.write(Buffer.concat([reply, response]), err => err ? reject(err) : resolve());
    });
  }
}

async function run({ cli, source, entry, refusalLine = false, typed = false, receive, send, verifier, timeoutMs = 5000, signal }) {
  if (signal !== undefined && !(signal instanceof AbortSignal)) throw Error('host.options');
  if (signal?.aborted) throw Error('host.cancelled');
  if (!isAbsolute(cli) || !isAbsolute(source) || typeof typed !== 'boolean' || !Number.isInteger(timeoutMs) ||
      timeoutMs < 1 || timeoutMs > 30000 || typeof refusalLine !== 'boolean' ||
      (entry !== undefined && (typeof entry !== 'string' || !/^[a-zA-Z0-9_][a-zA-Z0-9_-]{0,127}$/.test(entry))) ||
      [receive, send, verifier].some(fn => fn !== undefined && typeof fn !== 'function')) {
    throw Error('host.options');
  }
  const args = ['host', source];
  if (entry !== undefined) args.push('--entry', entry);
  args.push('--budget');
  if (refusalLine) args.push('--refusal-line');
  if (typed) args.push('--typed');
  if (receive) args.push('--channel-read');
  if (send) args.push('--channel-write');
  if (verifier) args.push('--verify-ml-dsa-65');
  const child = spawn(cli, args, { stdio: 'pipe', windowsHide: true });
  const control = new AbortController();
  const closed = once(child, 'close');
  let diagnostic = '', timer, cancel;
  child.stderr.setEncoding('utf8').on('data', chunk => {
    if (diagnostic.length <= 4096) diagnostic += chunk.slice(0, 4097 - diagnostic.length);
  });
  // An early child exit can close its input independently of the write callback.
  child.stdin.on('error', () => child.kill());
  try {
    const deadline = new Promise((_, reject) => {
      timer = setTimeout(() => reject(Error('host.timeout')), timeoutMs);
      cancel = () => reject(Error('host.cancelled'));
      signal?.addEventListener('abort', cancel, { once: true });
      if (signal?.aborted) cancel();
    });
    const [failure, [code]] = await Promise.race([
      Promise.all([serve(child, { receive, send, verifier }, control.signal), closed]),
      deadline,
    ]);
    if (failure) throw Error(failure);
    if (code !== 0 && code !== 1) throw Error('host.execution');
    const declined = refusalLine && code === 1;
    let records;
    try {
      if (diagnostic.length > 4096) throw Error();
      records = diagnostic.trimEnd().split(/\r?\n/).map(line => JSON.parse(line));
    } catch {
      throw Error('host.diagnostic');
    }
    const [budget, refusal] = records;
    if (records.length !== (declined ? 2 : 1) || budget?.schema !== 'qwain.budget.v1') throw Error('host.budget');
    if (declined) {
      if (refusal?.schema !== 'qwain.host.refusal.v1' ||
          !Number.isSafeInteger(refusal.line) || refusal.line < 1) throw Error('host.refusal');
      return { code, budget, refusalLine: refusal.line };
    }
    return { code, budget };
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', cancel);
    control.abort();
    if (child.exitCode === null && child.signalCode === null) child.kill();
    await closed.catch(() => {});
  }
}

// Batch mode. Record reads and verdicts in bounded memory, replay them once,
// and withhold all outgoing bytes until the complete interaction agrees.
async function compare({ cli, source, entry, refusalLine, receive, verifier, allowWrite = false, timeoutMs, signal }) {
  if (typeof allowWrite !== 'boolean') throw Error('host.options');
  const events = [];
  const output = [];
  const base = { cli, source, entry, refusalLine, timeoutMs, signal };
  const first = await run({
    ...base,
    receive: receive && (async signal => {
      const data = await receive(signal);
      if (!Buffer.isBuffer(data) || data.length > MAX) throw Error('host.length');
      const snapshot = Buffer.from(data);
      events.push({ op: 'R', data: snapshot });
      return snapshot;
    }),
    verifier: verifier && (async (data, sig, signal) => {
      const valid = await verifier(data, sig, signal);
      events.push({ op: 'V', data, sig, valid });
      return valid;
    }),
    send: allowWrite ? data => {
      events.push({ op: 'W', data });
      output.push(data);
    } : undefined,
  });
  let index = 0;
  function replay(op, data, sig) {
    const e = events[index++];
    if (e?.op !== op || (data && !e.data.equals(data)) || (sig && !e.sig.equals(sig))) {
      throw Error('host.disagreement');
    }
    return e;
  }
  const second = await run({
    ...base, typed: true,
    receive: receive && (() => replay('R').data),
    verifier: verifier && ((data, sig) => replay('V', data, sig).valid),
    send: allowWrite ? data => replay('W', data) : undefined,
  });
  if (index !== events.length || first.code !== second.code ||
      first.refusalLine !== second.refusalLine) throw Error('host.disagreement');
  return { ...first, typedBudget: second.budget, output: first.code === 0 ? output : [] };
}

module.exports = { frames, mlDsa65, run, compare, blockVerifier, MAX_BLOCK, MAX, SIG };
