const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { execFileSync } = require('node:child_process');
const { pathToFileURL } = require('node:url');
const core = require('../src/core.cjs');
const repair = require('../src/repair.cjs');
const cli = process.env.QWAIN_BIN;
const examples = path.resolve(__dirname, '../../../examples');
const boundary = fs.readFileSync(path.join(examples, 'shop/boundary.qw'), 'utf8');
const state = source => ({ doc: { uri: 'untitled:case.qw' }, source });

function scratch(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'qwain-repair-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test('one failure, its exact Why event, one trial and a fresh check of the result', { skip: !cli }, async () => {
  const source = '# 🌌\r\n' + boundary.replace(/\r?\n/g, '\r\n');
  const run = (mode, arg) => core.request(cli, source, mode, arg);
  const why = await run('views', '@5');
  const report = await run('repair', { line: 5, sites: true });
  assert.equal(report.status, 'inspected');
  assert.equal(report.probes, 0);
  assert.deepEqual(report.sites.map(s => s.target), ['e1', 'e3']);
  const [site] = report.sites;
  assert.equal(why.steps.find(s => s.id === site.event).target, site.target);
  assert.equal(site.action, 'branch');
  assert.equal(site.value, false);
  const checked = await run('repair', { line: 5, target: site.target, replacement: 'total >= 50' });
  assert.equal(checked.probes, 1);
  const [fix] = repair.candidates(state(source), checked, 5);
  const { text } = repair.resolve(state(source), fix);
  assert.equal(text, source.replace('> 50', '>= 50'));
  assert.deepEqual((await core.request(cli, text, 'verify')).passed, [4, 5, 6]);
  assert.throws(() => repair.candidates(state(source), checked, 4), /changed/);
  assert.throws(() => repair.resolve(state(source), { ...fix, offset: fix.offset + 1 }), /changed/);
  await assert.rejects(run('repair', { line: 4 }), /repair.passed/);
  await assert.rejects(run('repair', { line: 5, target: 'e2', replacement: '3' }), /outside_slice/);
  await assert.rejects(run('repair', { line: 5, target: 'e1', replacement: 'total > 51' }), /example_failed/);
});

test('a proposed expression is one bounded stdin line, never part of a command', { skip: !cli }, async () => {
  const source = 'fn text() -> str:\n\texamples:\n\t\t() => "a & b"\n\treturn "b"\n';
  const submit = replacement => core.request(cli, source, 'repair', { line: 3, target: 'e1', replacement });
  for (const text of ['', 'a\nb', 'a\rb', '\0', 'x'.repeat(4097), '🌌'.repeat(1025), '\ud800']) {
    await assert.rejects(submit(text), /invalid_expression/);
  }
  await assert.rejects(core.request(cli, source, 'repair', { line: 3, target: '../e1', replacement: '1' }),
    /outside_slice/);
  const checked = await submit('"a & b"');
  assert.equal(checked.sites[0].replacement, '"a & b"');
});

test('a saved repair requires exact sources and a new trial, even with a passing claim', { skip: !cli }, async t => {
  const dir = scratch(t);
  const file = path.join(dir, 'review/review.json');
  fs.writeFileSync(path.join(dir, 'input.qw'), boundary);
  execFileSync(cli, ['repair', 'input.qw', '4', '--out', 'review'], { cwd: dir, windowsHide: true });
  const read = () => repair.saved(state(boundary), file);
  const run = (mode, arg) => core.request(cli, boundary, mode, arg);
  const { fixes, line } = await read();
  assert.equal((await repair.replay(state(boundary), line, fixes[0], run)).report.total, 3);
  await assert.rejects(repair.saved(state(boundary + ' '), file), /changed/);
  await assert.rejects(repair.saved(state(boundary), path.join(dir, 'review/candidate.qw')), /review\.json/);
  const record = JSON.parse(fs.readFileSync(file, 'utf8'));
  record.sites[0].replacement = 'true';
  const write = () => fs.writeFileSync(file, JSON.stringify(record));
  write();
  await assert.rejects(repair.replay(state(boundary), line, (await read()).fixes[0], run), /example_failed/);
  record.sites[0].path = '../other.qw';
  write();
  await assert.rejects(read(), /changed/);
  record.sites[0].path = '';
  record.sites[0].offset++;
  write();
  await assert.rejects(read(), /changed/);
});

test('a saved project edit names its module and binds every source, including unopened dependencies',
  { skip: !cli }, async t => {
    const dir = scratch(t);
    fs.cpSync(path.join(examples, 'league'), dir, { recursive: true });
    const uri = p => pathToFileURL(path.join(dir, p)).href;
    const rules = 'cup/rules.qw';
    const before = fs.readFileSync(path.join(dir, rules), 'utf8');
    fs.writeFileSync(path.join(dir, rules), before.replace('>= passing', '> passing'));
    execFileSync(cli, ['repair', '.', 'main.qw:7', '--out', 'review'], { cwd: dir, windowsHide: true });
    const group = core.diskProject(dir, undefined, uri, []);
    await group.load(cli);
    const project = { ...group, path: 'main.qw' };
    const local = { index: { project } };
    const file = path.join(dir, 'review/review.json');
    const { fixes, line } = await repair.saved(local, file);
    const run = (mode, arg) => core.projectRun(cli, local.index, mode, arg);
    const { fix, report } = await repair.replay(local, line, fixes[0], run);
    assert.equal(report.files, 3);
    assert.equal(report.failures, 5);
    assert.equal(fix.path, rules);
    const edit = repair.resolve(local, fix);
    assert.equal(edit.text, before);
    const expected = repair.snapshot(local, edit);
    await assert.rejects(run('repair', { line, target: 'e1', replacement: 'true' }), /outside_slice/);
    await assert.rejects(run('repair', { line, path: '../lib.qw', target: 'e1', replacement: 'true' }), /outside_slice/);
    const member = group.members.get(uri(rules));
    group.members.set(member.uri, { ...member, text: edit.text });
    repair.match(local, expected);
    const result = await run('verify');
    assert.equal(result.passed, 7);
    assert.equal(result.total, 7);
    await assert.rejects(repair.saved(local, file), /changed/);
    group.members.set(member.uri, member);
    const middle = group.members.get(uri('cup/round.qwain'));
    group.members.set(middle.uri, { ...middle, text: middle.text + '# unsaved\n' });
    await assert.rejects(repair.saved(local, file), /changed/);
    await group.confirmDisk(cli);
    fs.appendFileSync(path.join(dir, 'cup/round.qwain'), '# changed on disk\n');
    await assert.rejects(group.confirmDisk(cli), /changed/);
  });

test('a post-edit check requires the full frame and each source exactly once', () => {
  const a = { path: 'a.qw', source: '' }, b = { path: 'b.qw', source: '' };
  const local = { index: { project: { entry: 'a', members: new Map([
    ['a', { path: a.path, text: a.source }], ['b', { path: b.path, text: b.source }]
  ]) } } };
  repair.match(local, [a, b]);
  for (const files of [[a], [b, a], [a, a], [a, { ...b, source: ' ' }], [a, b, b]]) {
    assert.throws(() => repair.match(local, files), /changed/);
  }
});
