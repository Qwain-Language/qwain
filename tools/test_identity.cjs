// Throwaway loopback identities for the two TLS exercises.
'use strict';
const { spawnSync } = require('node:child_process');

function identity(ip = '127.0.0.1') {
  const result = spawnSync('openssl', [
    'req', '-new', '-x509', '-days', '1', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
    '-noenc', '-keyout', '-', '-subj', '/CN=localhost', '-addext', 'subjectAltName=IP:' + ip,
  ], { timeout: 10000, windowsHide: true });
  const split = result.stdout?.indexOf('-----BEGIN CERTIFICATE-----');
  if (result.status !== 0 || !(split > 0)) throw Error('This test requires OpenSSL 3 on PATH.');
  return { cert: result.stdout.subarray(split), key: result.stdout.subarray(0, split) };
}

module.exports = { identity };
