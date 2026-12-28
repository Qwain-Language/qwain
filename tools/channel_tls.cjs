// One authenticated batch per connection. Only the trusted parent owns TLS.
// Peers exchange data frames. The child's request/reply pipes stay private.
'use strict';
const tls = require('node:tls');
const { isIPv4 } = require('node:net');
const { X509Certificate } = require('node:crypto');
const { once } = require('node:events');
const { isDeepStrictEqual } = require('node:util');
const { compare, frames, MAX, MAX_BLOCK, SIG } = require('./channel_host.cjs');

const BLOCK = 'qwain-block/1';
const PROTOCOL = 'qwain-batch/1';
const READY = 82, ACCEPTED = 65, REJECTED = 78;

function localAddress(ip) {
  if (!isIPv4(ip)) return false;
  const [a, b] = ip.split('.').map(Number);
  return ip === '127.0.0.1' || a === 10 || (a === 192 && b === 168) ||
    (a === 172 && b >= 16 && b <= 31);
}

function policy({ address, port, cert, key, peer, signal, timeoutMs = 5000 }, listener, protocol) {
  if (!localAddress(address) || !Number.isInteger(port) || port < (listener ? 0 : 1) ||
      port > 65535 || !Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 30000 ||
      (signal !== undefined && !(signal instanceof AbortSignal)) ||
      ![cert, key, peer].every(x => Buffer.isBuffer(x) && x.length && x.length <= 65536)) {
    throw Error('transport.options');
  }
  if (signal?.aborted) throw Error('transport.cancelled');
  try {
    const pin = new X509Certificate(peer);
    if (pin.raw.equals(new X509Certificate(cert).raw)) throw Error();
    // Trust only this explicit peer, never the system's CA set. Match the
    // exact leaf as well, even if a configured certificate could issue others.
    const options = {
      key: Buffer.from(key), cert: Buffer.from(cert), ca: pin.toString(),
      minVersion: 'TLSv1.3', rejectUnauthorized: true, ALPNProtocols: [protocol],
    };
    return { address, port, options, pin, signal, timeoutMs };
  } catch {
    throw Error('transport.identity');
  }
}

async function connection(state, config, ready) {
  const { address: host, port, options, timeoutMs, pin } = config;
  const { signal } = state.control;
  let socket;
  if (ready) {
    const server = state.server = tls.createServer({
      ...options, requestCert: true, handshakeTimeout: timeoutMs,
    });
    server.on('error', () => state.stop('transport.listen'));
    server.on('tlsClientError', () => state.stop('transport.peer'));
    server.maxConnections = 1;
    server.on('connection', raw => {
      if (state.raw || signal.aborted) return raw.destroy();
      state.raw = raw;
      server.close();
    });
    server.on('secureConnection', peer => {
      peer.on('error', () => state.stop('transport.closed'));
      if (signal.aborted) peer.destroy();
    });
    server.listen({ host, port, exclusive: true, signal });
    await once(server, 'listening', { signal });
    const incoming = once(server, 'secureConnection', { signal });
    try {
      ready(server.address().port);
    } catch {
      state.stop('transport.listen');
    }
    [socket] = await incoming;
  } else {
    socket = state.socket = tls.connect({ ...options, host, port, family: 4 });
    socket.on('error', () => state.stop('transport.peer'));
    await once(socket, 'secureConnect', { signal });
  }
  state.socket = socket;
  if (signal.aborted || !socket.authorized || socket.alpnProtocol !== options.ALPNProtocols[0] ||
      !socket.getPeerCertificate()?.raw?.equals(pin.raw)) throw Error('transport.peer');
  // A disconnect while a child waits for a local callback also cancels it.
  socket.on('close', () => state.stop('transport.closed'));
  socket.setNoDelay(true);
  return socket;
}

function write(socket, data) {
  const header = Buffer.alloc(4);
  header.writeUInt32BE(data.length);
  return new Promise((resolve, reject) => {
    socket.write(Buffer.concat([header, data]), err => err ? reject(err) : resolve());
  });
}

async function controlByte(read, signal) {
  const data = await read(signal);
  if (data.length !== 1) throw Error('transport.protocol');
  return data[0];
}

async function checked(job) {
  const result = await compare(job);
  if (!isDeepStrictEqual(result.budget, result.typedBudget)) throw Error('transport.budget');
  return result;
}

async function produce(state, job, read) {
  const { socket, control: { signal } } = state;
  if (await controlByte(read, signal) !== READY) throw Error('transport.protocol');
  const result = await checked({ ...job, signal, timeoutMs: state.timeoutMs });
  signal.throwIfAborted();
  if (result.code !== 0 || !result.output.length) throw Error('transport.source');
  // From here on a lost receipt cannot tell us whether the receiver accepted
  // the batch. Never reconnect, repeat a write or claim a definite failure.
  state.pending = true;
  await write(socket, Buffer.from([result.output.length]));
  for (const data of result.output) await write(socket, data);
  const receipt = await controlByte(read, signal);
  if (receipt !== ACCEPTED && receipt !== REJECTED) throw Error('transport.protocol');
  state.pending = false;
  return { accepted: receipt === ACCEPTED, count: result.output.length };
}

async function consume(state, job, read) {
  const { socket, control: { signal } } = state;
  await write(socket, Buffer.from([READY]));
  const count = await controlByte(read, signal);
  if (count < 1 || count > 16) throw Error('transport.count');
  let remaining = count;
  const result = await checked({
    ...job, signal, timeoutMs: state.timeoutMs,
    receive: async childSignal => {
      if (!remaining) throw Error('transport.count');
      const data = await read(childSignal);
      remaining--;
      return data;
    },
  });
  signal.throwIfAborted();
  const accepted = result.code === 0 && remaining === 0;
  await write(socket, Buffer.from([accepted ? ACCEPTED : REJECTED]));
  return { accepted, output: accepted ? result.output : [] };
}

async function batch(endpoint, job, ready) {
  if (!job || (!ready && job.allowWrite !== true) || (ready && job.receive !== undefined) ||
      (job.allowWrite !== undefined && typeof job.allowWrite !== 'boolean')) {
    throw Error('transport.options');
  }
  return transfer(endpoint, ready, PROTOCOL, (state, read) =>
    (ready ? consume : produce)(state, job, read));
}

async function transfer(endpoint, ready, protocol, exchange) {
  const config = policy(endpoint, Boolean(ready), protocol);
  const control = new AbortController();
  const state = {
    control, timeoutMs: config.timeoutMs, deadline: performance.now() + config.timeoutMs, pending: false,
    stop(code) {
      if (!control.signal.aborted) control.abort(code);
      state.socket?.destroy();
      state.raw?.destroy();
    },
  };
  const cancel = () => state.stop('transport.cancelled');
  config.signal?.addEventListener('abort', cancel, { once: true });
  const timer = setTimeout(() => state.stop('transport.timeout'), config.timeoutMs);
  try {
    const socket = await connection(state, config, ready);
    const read = frames(socket);
    return await exchange(state, read);
  } catch (error) {
    if (state.pending) throw Error('transport.unconfirmed');
    if (control.signal.aborted) throw Error(control.signal.reason);
    if (['transport.budget', 'transport.count', 'transport.peer', 'transport.protocol', 'transport.source'].includes(error?.message)) {
      throw error;
    }
    throw Error('transport.failed');
  } finally {
    clearTimeout(timer);
    config.signal?.removeEventListener('abort', cancel);
    if (state.server?.listening) state.server.close();
    state.socket?.destroy();
    state.raw?.destroy();
  }
}

function acceptOnce(endpoint, job, onListening = () => {}) {
  if (typeof onListening !== 'function') throw Error('transport.options');
  return batch(endpoint, job, onListening);
}

function sendOnce(endpoint, job) {
  return batch(endpoint, job, null);
}

// Blocks use a distinct ALPN so a batch can never be interpreted as a
// checkpoint. Both lengths and receipt fields use network byte order.
const { snapshot, digest, receiver } = require('./block_host.cjs');
const DUPLICATE = 68;

async function sendBlock(endpoint, data) {
  const { message, signature } = snapshot(data.message, data.signature);
  return transfer(endpoint, null, BLOCK, async (state, read) => {
    const { socket, control: { signal } } = state;
    if (await controlByte(read, signal) !== READY) throw Error('transport.protocol');
    const size = Buffer.alloc(4);
    size.writeUInt32BE(message.length);
    state.pending = true;
    await write(socket, size);
    for (let i = 0; i < message.length; i += MAX) await write(socket, message.subarray(i, i + MAX));
    await write(socket, signature);
    const reply = await read(signal);
    if (reply.length === 1 && reply[0] === REJECTED) return { accepted: false };
    if (reply.length !== 37 || ![ACCEPTED, DUPLICATE].includes(reply[0]) ||
        !reply.readUInt32BE(1) || !digest(message).equals(reply.subarray(5))) {
      throw Error('transport.protocol');
    }
    return { accepted: true, duplicate: reply[0] === DUPLICATE,
      position: reply.readUInt32BE(1), id: reply.subarray(5) };
  });
}

async function acceptBlock(endpoint, job, onListening = () => {}) {
  if (typeof onListening !== 'function') throw Error('transport.options');
  const apply = receiver(job);
  return transfer(endpoint, onListening, BLOCK, async (state, read) => {
    const { socket, control: { signal } } = state;
    await write(socket, Buffer.from([READY]));
    const header = await read(signal);
    if (header.length !== 4) throw Error('transport.protocol');
    const length = header.readUInt32BE();
    if (!length || length > MAX_BLOCK) throw Error('transport.protocol');
    const message = Buffer.alloc(length);
    for (let i = 0; i < length; i += MAX) {
      const part = await read(signal);
      if (part.length !== Math.min(MAX, length - i)) throw Error('transport.protocol');
      part.copy(message, i);
    }
    const signature = await read(signal);
    if (signature.length !== SIG) throw Error('transport.protocol');
    const result = await apply({ message, signature }, signal, state.timeoutMs, state.deadline);
    signal.throwIfAborted();
    if (result.accepted) {
      const receipt = Buffer.alloc(37);
      receipt[0] = result.duplicate ? DUPLICATE : ACCEPTED;
      receipt.writeUInt32BE(result.position, 1);
      result.id.copy(receipt, 5);
      await write(socket, receipt);
    } else {
      await write(socket, Buffer.from([REJECTED]));
    }
    return result;
  });
}

module.exports = { sendOnce, acceptOnce, sendBlock, acceptBlock };
