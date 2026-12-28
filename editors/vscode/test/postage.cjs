'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const cli = process.env.QWAIN_BIN;
const demo = path.resolve(__dirname, '../../../examples/postage');

function project(t, restore = true) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'qwain-deps-'));
  t.after(() => fs.promises.rm(temp, { recursive: true, force: true }));
  const root = path.join(temp, 'Мой магазин');
  fs.mkdirSync(root);
  for (const name of ['main.qw', 'offer.qw', 'qwain.toml', 'qwain.lock']) {
    fs.copyFileSync(path.join(demo, name), path.join(root, name));
  }
  // Some Windows builds of Node 24 change non-ASCII names in recursive cpSync.
  for (const name of ['original', 'higher', 'capped']) {
    const dir = path.join('packages', name);
    fs.mkdirSync(path.join(root, dir), { recursive: true });
    for (const file of ['price.qwain', 'rates.qw']) {
      fs.copyFileSync(path.join(demo, dir, file), path.join(root, dir, file));
    }
  }
  const run = (...args) => execFileSync(cli, args, { cwd: root, encoding: 'utf8' });
  if (restore) run('deps', 'restore');
  const read = file => fs.readFileSync(path.join(root, file), 'utf8');
  return { root, run, read };
}

module.exports = project;
