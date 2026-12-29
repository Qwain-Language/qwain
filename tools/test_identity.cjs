// Throwaway loopback identities for the two TLS exercises.
'use strict';
const childProcess = require('node:child_process');
const { X509Certificate, createPrivateKey } = require('node:crypto');

const options = { timeout: 10000, windowsHide: true };
function cause(result) {
  if (result.error) {
    const code = result.error.code;
    return /^(ENOENT|EACCES|EPERM|ETIMEDOUT|ENOBUFS|ENOMEM|EAGAIN|EINVAL)$/.test(code)
      ? code : 'spawn failed';
  }
  if (result.signal) return /^SIG(KILL|TERM|ABRT|SEGV|INT)$/.test(result.signal)
    ? result.signal : 'interrupted';
  if (result.status !== 0) return Number.isInteger(result.status) ? 'exit ' + result.status : 'no exit status';
  return null;
}

function failed(reason) {
  // req writes the private key to stdout. Never forward output or Error objects.
  const probe = childProcess.spawnSync('openssl', ['version'], options);
  const version = !cause(probe) && /^OpenSSL \d{1,3}\.\d{1,3}\.\d{1,4}[a-z]?\b/.exec(probe.stdout?.toString('ascii'));
  const detail = version ? version[0] : 'OpenSSL version unavailable (' + (cause(probe) || 'unrecognized') + ')';
  throw Error('TLS test identity: openssl req: ' + reason + '. ' + detail + '. Requires OpenSSL 3 on PATH.');
}

function identity(ip = '127.0.0.1') {
  const result = childProcess.spawnSync('openssl', [
    'req', '-new', '-x509', '-days', '1', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
    '-noenc', '-keyout', '-', '-subj', '/CN=localhost', '-addext', 'subjectAltName=IP:' + ip,
  ], options);
  const reason = cause(result);
  if (reason) failed(reason);
  const split = result.stdout?.indexOf('-----BEGIN CERTIFICATE-----');
  if (!(split > 0)) failed('missing key or certificate');
  const cert = result.stdout.subarray(split);
  const key = result.stdout.subarray(0, split);
  let matches;
  try {
    matches = new X509Certificate(cert).checkPrivateKey(createPrivateKey(key));
  } catch {
    failed('invalid key or certificate');
  }
  if (!matches) failed('key does not match certificate');
  return { cert, key };
}

module.exports = { identity };
