// A local checkpoint and its replay index advance in the same transaction.
// No external writes or application callbacks may be replayed as effects.
'use strict';
const { hash } = require('node:crypto');
const { closeSync, openSync, statSync } = require('node:fs');
const { isAbsolute } = require('node:path');
const { isDeepStrictEqual } = require('node:util');
const { blockVerifier, compare, MAX_BLOCK, MAX, SIG } = require('./channel_host.cjs');

const digest = data => hash('sha256', data, 'buffer');

function snapshot(message, signature) {
  if (!Buffer.isBuffer(message) || !message.length || message.length > MAX_BLOCK ||
      !Buffer.isBuffer(signature) || signature.length !== SIG) throw Error('block.length');
  return { message: Buffer.from(message), signature: Buffer.from(signature) };
}

function options({ database, publicKey, context }) {
  if (typeof database !== 'string' || !isAbsolute(database) || !context?.length) {
    throw Error('block.options');
  }
  const verify = blockVerifier(publicKey, context);
  return { database, verify, policy: digest(Buffer.concat([publicKey, context])) };
}

function connect(database) {
  // Never silently recreate a lost replay index.
  if (!statSync(database).isFile()) throw Error('block.database');
  const { DatabaseSync } = require('node:sqlite');
  const db = new DatabaseSync(database, { timeout: 0 });
  try {
    db.exec('PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL');
    return db;
  } catch (e) {
    db.close();
    throw e;
  }
}

function createLedger(job, initial = Buffer.alloc(0)) {
  const { database, policy } = options(job);
  if (!Buffer.isBuffer(initial) || initial.length > MAX ||
      !Number.isSafeInteger(job.capacity) || job.capacity < 1 || job.capacity > 0xffffffff) {
    throw Error('block.options');
  }
  closeSync(openSync(database, 'wx', 0o600));
  const db = connect(database);
  try {
    db.exec('BEGIN IMMEDIATE;' +
      'CREATE TABLE head (singleton INTEGER PRIMARY KEY CHECK(singleton=1), policy BLOB NOT NULL,' +
      ' capacity INTEGER NOT NULL, position INTEGER NOT NULL, state BLOB NOT NULL) STRICT;' +
      'CREATE TABLE applied (id BLOB PRIMARY KEY, position INTEGER UNIQUE NOT NULL) STRICT');
    db.prepare('INSERT INTO head VALUES (1, ?, ?, 0, ?)').run(policy, job.capacity, initial);
    db.exec('COMMIT');
  } finally {
    db.close();
  }
}

function lookup(db, policy, id) {
  const head = db.prepare('SELECT * FROM head WHERE singleton=1').get();
  if (!head || !policy.equals(head.policy)) throw Error('block.policy');
  const seen = db.prepare('SELECT position FROM applied WHERE id=?').get(id);
  if (seen) return { accepted: true, duplicate: true, id, position: seen.position };
  if (head.position >= head.capacity) return { accepted: false };
  return { position: head.position, state: Buffer.from(head.state) };
}

async function reduce(job, state, message, signal, timeoutMs) {
  let index = -1;
  const result = await compare({
    cli: job.cli, source: job.source, signal, timeoutMs, allowWrite: true,
    receive() {
      if (index === -1) {
        index = 0;
        return state;
      }
      if (index > message.length) throw Error('block.eof');
      const part = message.subarray(index, index + MAX);
      index += part.length || 1;
      return part;
    },
  });
  if (!isDeepStrictEqual(result.budget, result.typedBudget)) throw Error('transport.budget');
  if (result.code || index !== message.length + 1 || result.output.length !== 1) return null;
  return result.output[0];
}

// Freeze host choices before listening. The optional local check can impose
// application rules on a private copy. It cannot replace signature verification.
function receiver(job) {
  const { database, verify, policy } = options(job);
  const { cli, source, validate } = job;
  if (!isAbsolute(cli) || !isAbsolute(source) ||
      (validate !== undefined && typeof validate !== 'function')) throw Error('block.options');
  return async ({ message, signature }, signal, timeoutMs, deadline) => {
    signal.throwIfAborted();
    if (!await verify(message, signature)) return { accepted: false };
    signal.throwIfAborted();
    const id = digest(message);
    const db = connect(database);
    try {
      const current = lookup(db, policy, id);
      if (current.accepted !== undefined) return current;
      if (validate) {
        const cancel = Promise.withResolvers();
        const abort = () => cancel.reject(Error('block.cancelled'));
        signal.addEventListener('abort', abort, { once: true });
        try {
          const check = validate(Buffer.from(message), current.position + 1, signal);
          if (await Promise.race([check, cancel.promise]) !== true) return { accepted: false };
        } finally {
          signal.removeEventListener('abort', abort);
        }
      }
      signal.throwIfAborted();
      const next = await reduce({ cli, source }, current.state, message, signal, timeoutMs);
      if (!next) return { accepted: false };
      // Never hold a write lock over network, validation or Qwain work.
      db.exec('BEGIN IMMEDIATE');
      const latest = lookup(db, policy, id);
      if (latest.accepted !== undefined) return latest;
      if (latest.position !== current.position) return { accepted: false };
      const position = current.position + 1;
      db.prepare('INSERT INTO applied VALUES (?, ?)').run(id, position);
      db.prepare('UPDATE head SET position=?, state=? WHERE singleton=1').run(position, next);
      signal.throwIfAborted();
      if (performance.now() >= deadline) throw Error('block.timeout');
      db.exec('COMMIT');
      return { accepted: true, duplicate: false, id, position };
    } finally {
      // SQLite rolls back any open transaction on close.
      db.close();
    }
  };
}

async function applyBlock(job, data, { signal = new AbortController().signal, timeoutMs = 5000 } = {}) {
  if (!(signal instanceof AbortSignal) || !Number.isInteger(timeoutMs) ||
      timeoutMs < 1 || timeoutMs > 30000) throw Error('block.options');
  const deadline = performance.now() + timeoutMs;
  const clock = new AbortController();
  const timer = setTimeout(() => clock.abort(), timeoutMs);
  try {
    const control = AbortSignal.any([signal, clock.signal]);
    return await receiver(job)(snapshot(data.message, data.signature), control, timeoutMs, deadline);
  } finally { clearTimeout(timer); }
}

module.exports = { createLedger, applyBlock, receiver, snapshot, digest };
