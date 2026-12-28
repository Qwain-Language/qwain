'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const childProcess = require('node:child_process');
const { identity } = require('./test_identity.cjs');

const secret = 'private-test-marker';
const data = Buffer.from(secret + '\n-----BEGIN CERTIFICATE-----\n' + secret);
const version = { status: 0, stdout: Buffer.from('OpenSSL 3.4.2 ' + secret) };
for (const [label, req, probe, expected] of [
  ['timeout', { error: { code: 'ETIMEDOUT' }, signal: 'SIGTERM' }, version, 'ETIMEDOUT. OpenSSL 3.4.2'],
  ['missing executable', { error: { code: 'ENOENT' } }, { error: { code: 'ENOENT' } },
    'ENOENT. OpenSSL version unavailable (ENOENT)'],
  ['exit', { status: 1 }, version, 'exit 1. OpenSSL 3.4.2'],
  ['signal', { signal: 'SIGTERM' }, version, 'SIGTERM. OpenSSL 3.4.2'],
  ['missing output', { status: 0, stdout: Buffer.from(secret) }, version, 'missing key or certificate'],
  ['invalid PEM', { status: 0 }, version, 'invalid key or certificate'],
  ['unknown errors', { error: { code: secret } }, { status: 0, stdout: data },
    'spawn failed. OpenSSL version unavailable (unrecognized)'],
]) {
  test(label, t => {
    const calls = [];
    t.mock.method(childProcess, 'spawnSync', (file, args, options) => {
      assert.equal(file, 'openssl');
      assert.equal(options.timeout, 10000);
      assert.equal(options.windowsHide, true);
      calls.push(args[0]);
      return { stdout: data, stderr: data, ...(args[0] === 'version' ? probe : req) };
    });
    assert.throws(() => identity(), err => {
      assert.ok(err.message.includes(expected));
      assert.doesNotMatch(err.stack, /private-test-marker|BEGIN CERTIFICATE/);
      assert.equal(err.cause, undefined);
      return true;
    });
    assert.deepEqual(calls, ['req', 'version']);
  });
}
