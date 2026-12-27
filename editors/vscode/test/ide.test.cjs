const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const core = require('../src/core.cjs');
const why = require('../src/why.cjs');
const cli = process.env.QWAIN_BIN;
const boundary = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/boundary.qw'), 'utf8');

test('one recording serves all Why views and keeps the selected path distinct', { skip: !cli }, async () => {
  const source = 'fn f(x: int) -> int:\n\tlet unused = x + 1\n\tif x > 2:\n\t\treturn x\n\treturn 0';
  const report = await core.request(cli, source, 'views', 'f(3)');
  assert.equal(report.view, 'trace');
  assert.equal(report.recorded, report.steps.length);
  assert.deepEqual(report.selected, (await core.request(cli, source, 'call', 'f(3)')).steps.map(s => s.id));
  assert.equal(report.decisions.length, 1);
  const dead = report.steps.find(s => s.name === 'unused');
  assert.ok(dead && !report.selected.includes(dead.id));
  const html = why.render(report);
  for (const name of ['Summary', 'Layers', 'Trace']) assert.ok(html.includes('data-tab="' + name + '"'));
  assert.match(html, /outside result/);
  assert.ok(html.includes('data-jump="0-' + report.decisions[0] + '"'));
  assert.ok(html.includes('id="s0-' + report.decisions[0] + '"'));
});

test('long traces link late decisions and reject incomplete recordings', { skip: !cli }, async () => {
  const source = 'fn last(n: int) -> int:\n\tvar x = 0\n\tfor i in 0..n:\n\t\tx = x + 1\n\tif x >= 160:\n\t\treturn 1\n\treturn 0';
  const pair = await core.request(cli, source, 'compare', ['last(150)', 'last(180)']);
  const html = why.render(pair);
  for (const [side, event] of [pair.decision.left, pair.decision.right].entries()) {
    assert.ok(event.id > 128);
    assert.ok(html.includes('data-jump="' + side + '-' + event.id + '"'));
    assert.ok(html.includes('id="s' + side + '-' + event.id + '"'));
  }
  await assert.rejects(core.request(cli, source, 'views', 'last(9000)'), /why\.incomplete_trace/);
});

test('comparison keeps separate event and source addresses and exact examples', { skip: !cli }, async () => {
  const report = await core.request(cli, boundary, 'compare', ['@4', 'shipping(51)']);
  assert.equal(report.left.status, 'failed');
  assert.equal(report.left.example.line, 4);
  assert.equal(report.right.status, 'observed');
  assert.equal(report.changed, true);
  assert.equal(report.decision.left.value, false);
  assert.equal(report.decision.right.value, true);
  const html = why.render(report);
  assert.match(html, /First differing decision/);
  assert.match(html, /Changed input previews/);
  assert.doesNotMatch(html, /Preview fix/);
  for (const [index, side] of [report.left, report.right].entries()) {
    for (const step of side.steps) assert.ok(html.includes('id="s' + index + '-' + step.id + '"'));
  }
  assert.ok(html.includes('data-index="' + report.left.steps.length + '"'));
  const same = await core.request(cli, boundary, 'compare', ['@3', '@4']);
  assert.equal(same.changed, false);
  assert.match(why.render(same), /Same outcome/);
  for (const arg of [['@3'], ['@3', ''], ['@4', 'x\nignored'], ['a\0', 'b'], ['x','я'.repeat(2049)]]) {
    await assert.rejects(core.request(cli, boundary, 'compare', arg), /why.query/);
  }
  await assert.rejects(core.request(cli, boundary, 'compare', ['@1','@4']), /example.unknown/);
});

test('comparison escapes text in both calls and preserves large inputs', { skip: !cli }, async () => {
  const source = 'fn f(x: int, text: str) -> str:\n\treturn text';
  const pair = await core.request(cli, source, 'compare',
    ['f(9223372036854775807,"</button><img src=x>")', 'f(1,"</script><script>alert(1)</script>")']);
  const html = why.render(pair);
  assert.match(html, /9223372036854775807/);
  assert.match(html, /&lt;img/);
  assert.doesNotMatch(html, /<img|<script>alert/);
  assert.deepEqual(why.trials(pair), []);
});

test('one-at-a-time trials change only the requested argument in A', { skip: !cli }, async () => {
  const source = fs.readFileSync(path.resolve(__dirname, '../../../examples/why-xor/xor.qw'), 'utf8');
  const pair = await core.request(cli, source, 'compare', ['@9','@13']);
  const probes = why.trials(pair);
  assert.deepEqual(probes, [
    { name: 'a', call: 'predict(1,1,1,1,0)' },
    { name: 'b', call: 'predict(1,1,0,-2,0)' }
  ]);
  assert.deepEqual(await Promise.all(probes.map(async p => (await core.request(cli, source, 'views', p.call)).actual)), [1, 0]);
  assert.match(why.render(pair), /Try only b/);
  assert.deepEqual(why.trials({ ...pair, left: { ...pair.left, before: {} } }), []);
  assert.deepEqual(why.trials({ ...pair, left: { ...pair.left, inputs: pair.left.inputs.slice(0,4) } }), []);
  pair.left.inputs[0] = { $integer: '0)\nprobe()' };
  assert.deepEqual(why.trials(pair), []);
});

test('offer only a known per-user install location, never a project executable', () => {
  const local = { LOCALAPPDATA: 'C:\\Users\\A B\\AppData\\Local', PATH: 'C:\\checkout' };
  assert.equal(core.installedPath('win32', local), local.LOCALAPPDATA + '\\Qwain\\bin\\qwain.exe');
  assert.equal(core.installedPath('linux', { HOME: '/home/a b' }), '/home/a b/.local/bin/qwain');
  assert.equal(core.installedPath('linux', { HOME: '.', PATH: '/tmp' }), undefined);
  assert.equal(core.installedPath('win32', { LOCALAPPDATA: 'C:folder' }), undefined);
  assert.equal(core.installedPath('darwin', { HOME: '/tmp' }), undefined);
});

test('only an absolute user setting can select the CLI', async () => {
  const setting = require('../package.json').contributes.configuration.properties['qwain.cliPath'];
  assert.equal(setting.scope, 'machine');
  assert.equal(setting.default, '');
  for (const file of [undefined, '', './qwain', 'qwain.exe']) {
    await assert.rejects(core.request(file, boundary, 'inspect'), /Select CLI/);
  }
  await assert.rejects(core.request(process.execPath, boundary, 'call', 'foo()\nignored'), /why.query/);
  await assert.rejects(core.request(process.execPath, 'é'.repeat(32769), 'inspect'), /limit.source/);
});

test('UTF-8 offsets round trip through UTF-16, tabs, emoji and CRLF', () => {
  const prefix = '# 🍒 Цена\r\n\tif ';
  const fix = { offset: Buffer.byteLength(prefix), original: 'price > 0', replacement: 'price >= 0' };
  const src = prefix + 'price > 0:\r\n';
  const edit = core.change(src, fix);
  assert.equal(src.slice(edit.start, edit.end), fix.original);
  assert.equal(edit.text, prefix + 'price >= 0:\r\n');
  assert.throws(() => core.change(src, { ...fix, offset: fix.offset - 1 }), /changed/);
  const doc = { version: 3, getText: () => src, languageId: 'qwain' };
  const saved = core.snapshot(doc);
  assert.ok(saved.current());
  doc.version++;
  assert.equal(saved.current(), false);
  doc.version--;
  doc.isClosed = true;
  assert.equal(saved.current(), false);
});

test('trace treats user data as text and preserves i64 and field-only failures', () => {
  const data = core.parse('{"num":9223372036854775807,"text":"-9223372036854775808"}');
  assert.equal(why.value(data.num), '9223372036854775807');
  assert.equal(why.value(data.text), '"-9223372036854775808"');
  const html = why.render({ function: 'f', status: 'failed', actual: 2, inputs: ['</h1><img src=x>'],
    steps: [{ function: 'f', line: 2, action: 'return', expression: '</code><script>alert()</script>', id: 1, data: [], control: [] }] });
  assert.doesNotMatch(html, /<img|<script>alert/);
  assert.match(html, /default-src 'none'/);
  assert.match(html, /&lt;img/);
  assert.equal(why.failure({ actual: 2, expected: 2, state: [{ field: 'held', expected: 4, actual: 5 }] }),
    'held expected 4, got 5');
});

test('type names retain the source vocabulary and skip ambiguous names', () => {
  const scope = { name: 'items', line: 1, params: [], slots: [['v', 'List[record#0]']], result: 'int' };
  const index = { functions: [scope], records: ['Item'] };
  assert.equal(core.typeAt(index, 2, '\treturn v', 8, 'v'), 'v: List[Item]');
  assert.equal(core.typeAt(index, 2, '\t# v', 3, 'v'), undefined);
  assert.equal(core.typeAt(index, 2, '\titem.v', 6, 'v'), undefined);
  scope.slots.push(['v', 'str']);
  assert.equal(core.typeAt(index, 2, '\treturn v', 8, 'v'), undefined);
});

test('field diagnostics ignore quotes, comments, ambiguous names and arithmetic', () => {
  const line = '\tPlayer(..p, +team: "🍒, +score", +score: score + extra) # +score';
  const err = 'call.field_exists score';
  const span = core.fieldRange(err, line);
  assert.equal(span[0], line.indexOf('+score:'));
  assert.equal(line.slice(...span), '+score');
  assert.equal(core.fieldRange(err, 'F(..p, +score, +score)'), undefined);
  assert.equal(core.fieldRange(err, 'return x +score'), undefined);
  assert.deepEqual(core.fieldRange('call.add_required team', '\tteam: name'), [1, 5]);
  assert.match(core.explainError(err), /already.*score/);
  assert.match(core.explainError('call.spread_override score'), /Update the source/);
  assert.match(core.explainError('call.add_required team'), /\+team/);
  assert.match(core.explainError('call.add_without_spread team'), /only after/);
});

test('both forms of adding fields run in the current document', { skip: !cli }, async () => {
  const src = fs.readFileSync(path.resolve(__dirname, '../../../examples/records.qw'), 'utf8');
  assert.deepEqual((await core.request(cli, src, 'inspect')).diagnostics, []);
  assert.equal((await core.request(cli, src, 'test')).passed.length, 3);
});

test('local edits preserve shorthand labels, interpolations, and names in other scopes', { skip: !cli }, async () => {
  const src = 'type Data:\n\tteam: str\nfn wrap(team: str) -> Data:\n\tlet row = Data(.team)\n' +
    '\tlet label = "🍒 {team} {{team}} {row.team}" # team\n\treturn row\nfn plain(team: int) -> int:\n\treturn team';
  const index = await core.request(cli, src, 'inspect');
  const word = core.symbolAt(index, src, { line: 2, character: 9 });
  assert.equal(word.symbol.uses.length, 3);
  const edits = await core.rename(cli, src, index, word, 'club');
  assert.deepEqual(edits.map(e => e.newText), ['club', 'team: club', 'club']);
  assert.equal(edits[1].range.start.character, src.split('\n')[3].indexOf('.team'));
  assert.equal(edits[2].range.start.character, src.split('\n')[4].indexOf('team'));
  assert.equal(core.symbolAt(index, src, { line: 4, character: src.split('\n')[4].lastIndexOf('team') }), undefined);
  await assert.rejects(core.rename(cli, src, index, word, 'row'), /already/);
  await assert.rejects(core.rename(cli, src, index, word, 'x\nreturn x'), /identifier/);
});

test('renaming a private function follows calls and skips strings', { skip: !cli }, async () => {
  const src = 'fn copy(x: int) -> int:\n\treturn x\nfn run() -> int:\n\tlet s = "copy(1)"\n\treturn copy(1)';
  const index = await core.request(cli, src, 'inspect');
  const word = core.symbolAt(index, src, { line: 4, character: 9 });
  const edits = await core.rename(cli, src, index, word, 'identity');
  assert.deepEqual(edits.map(e => e.range.start.line), [0, 4]);
});

test('a shadowed name, a public API, and a field conflict are never rewritten', { skip: !cli }, async () => {
  const src = 'pub fn f(x: int) -> int:\n\tif x > 0:\n\t\tlet x = 1\n\t\treturn x\n\treturn x';
  const index = await core.request(cli, src, 'inspect');
  assert.equal(core.symbolAt(index, src, { line: 0, character: 7 }).canRename, false);
  assert.equal(core.symbolAt(index, src, { line: 3, character: 9 }), undefined);
  const conflict = 'type Data:\n\tid: int\ntype Row:\n\tid: int\nfn make(d: Data) -> Row:\n\treturn Row(..d, +id: 42)';
  await assert.rejects(core.request(cli, conflict, 'inspect'), e => e.core && !e.fieldFix && /field_exists/.test(e.message));
});

test('two nested spreads keep their own field sources and ignore quoted decoys', { skip: !cli }, async () => {
  const src = 'type P:\n\tx: int\ntype Row:\n\tx: int\n\tlabel: str\ntype Entry:\n\tx: int\n\tlabel: str\n\tid: int\n' +
    'fn add(p: P) -> Entry:\n\treturn Entry(..Row(..p, +label: "🔥, ..p"), +id: 42) # ..p';
  const index = await core.request(cli, src, 'inspect');
  assert.equal(index.origins.length, 2);
  assert.match(core.originAt(index, src, src.indexOf('..Row')).label, /^Entry\n/);
  assert.match(core.originAt(index, src, src.indexOf('..p')).label, /^Row\n.*← p.x/);
  assert.equal(core.originAt(index, src, src.indexOf('..p"')), undefined);
  assert.equal(core.originAt(index, src, src.lastIndexOf('..p')), undefined);
});

test('the unsaved snapshot drives lenses, examples, Why and one checked edit', { skip: !cli }, async () => {
  const src = '# 🚀 Тариф\r\n' + boundary.replace(/\r?\n/g, '\r\n');
  const run = (mode, arg) => core.request(cli, src, mode, arg);
  const index = await run('inspect');
  assert.deepEqual(index.functions[0].examples, [4, 5, 6]);
  const one = await run('test', 5);
  assert.deepEqual(one.passed, []);
  assert.equal(why.failure(one.failures[0]), 'Expected 0, got 5');
  const graph = await run('why', 5);
  assert.deepEqual(graph, await run('call', 'shipping(50)'));
  assert.match(why.render(graph), /50 &gt; 50/);
  const trial = await run('fixes');
  const candidate = core.change(src, trial.fixes[0]).text;
  assert.equal(candidate, src.replace('> 50', '>= 50'));
  assert.deepEqual((await core.request(cli, candidate, 'test')).passed, [4, 5, 6]);
  await assert.rejects(run('why', 1), e => e.core && /example.unknown/.test(e.message));
});

test('project navigation, examples and Why share the same unsaved input', { skip: !cli }, async () => {
  const members = ['main.qw', 'cup/round.qwain', 'cup/rules.qw'].map(name => ({
    uri: 'file:///demo/' + name,
    text: fs.readFileSync(path.resolve(__dirname, '../../../examples/league', name), 'utf8')
      .replace(/\r?\n/g, '\r\n')
  }));
  const [main, round, rules] = members;
  rules.text = '# 🚀 Новый порог\r\n' + rules.text.replace('= 70)', '= 75)');
  const project = core.openProject(main.uri, [...members, { uri: 'file:///demo2/spare.qw', text: 'unused' }]);
  assert.equal(project.members.size, 3);
  const [app, stage, policy] = await Promise.all(members.map(m => core.inspectProject(cli, project, m.uri)));
  const call = core.symbolAt(stage, round.text, { line: 7, character: 9 });
  assert.equal(call.canRename, false);
  assert.equal(call.symbol.uses[0].uri, rules.uri);
  assert.deepEqual(call.symbol.uses[0].range.start, { line: 4, character: 7 });
  assert.equal(call.symbol.uses.length, 4);
  const type = core.symbolAt(app, main.text, { line: 0, character: 19 });
  assert.equal(type.symbol.uses[0].uri, rules.uri);
  assert.equal(type.symbol.uses[0].range.start.line, 1);
  assert.deepEqual(new Set(type.symbol.uses.map(use => use.uri)), new Set(members.map(m => m.uri)));
  const impact = await core.projectRun(cli, policy, 'impact', { id: call.symbol.fn.id, param: 'passing' });
  assert.deepEqual(impact.impact.map(row => row.chain[0]), ['cup.rules.qualifies', 'cup.round.current', 'main.invitation', 'main.main']);
  assert.deepEqual((await core.projectRun(cli, app, 'test')).failures.map(e => e.line), [7]);
  const trace = await core.projectRun(cli, app, 'why', 7);
  const pair = await core.projectRun(cli, app, 'compare', ['@7','invitation(75)']);
  assert.equal(pair.changed, true);
  assert.equal(pair.left.status, 'failed');
  assert.deepEqual(pair.left, await core.projectRun(cli, app, 'views', '@7'));
  assert.match(why.render(pair, app.project.modules), /Go to source">cup.rules L/);
  assert.ok(trace.steps.some(s => s.module === 'cup.rules'));
  assert.match(why.render(trace, app.project.modules), /Go to source">cup.rules L/);
  const local = core.symbolAt(app, main.text, { line: 4, character: 15 });
  assert.equal(local.canRename, true);
  assert.deepEqual((await core.rename(cli, main.text, app, local, 'points')).map(e => e.newText), ['points', 'score: points']);
  await assert.rejects(core.projectRun(cli, app, 'fixes'), /single-file/);
});

test('project origins cannot refer to other folders, schemes or invalid names', () => {
  const entry = 'file:///work/src/main.qw';
  for (const uri of ['file:///work/src2/b.qw', 'file:///work/src/../b.qw', 'file://host/work/src/b.qw',
    'file:///work/src/b.qw?x', 'file:///work/src/%0Ab.qw', 'untitled:b.qw', 'file:///work/src/b.txt']) {
    assert.equal(core.projectPath(entry, uri), undefined);
  }
  assert.equal(core.projectPath(entry, 'file:///work/src/x/lib.qwain'), 'x/lib.qwain');
});

test('only local Windows drive prefixes have equivalent URI spellings', () => {
  const entry = 'file:///C:/work/main.qw';
  for (const drive of ['c:', 'c%3A', 'C%3a']) {
    const alt = 'file:///' + drive + '/work/';
    const relative = process.platform === 'win32' ? 'lib.qw' : undefined;
    assert.equal(core.projectPath(entry, alt + 'lib.qw'), relative);
    assert.equal(core.projectPath(alt + 'main.qw', 'file:///C:/work/lib.qw'), relative);
  }
  for (const uri of ['file:///d%3A/work/lib.qw', 'file:///c:/Work/lib.qw',
    'file:///c%253A/work/lib.qw', 'file:///c%3A/work2/lib.qw', 'file:///c%3A/work/../lib.qw']) {
    assert.equal(core.projectPath(entry, uri), undefined);
  }
  assert.equal(core.projectPath('file://server/C:/work/main.qw', 'file://server/c:/work/lib.qw'), undefined);
});

test('manifest overlays only named buffers and reports the selected entry', { skip: !cli }, async () => {
  const dir = path.resolve(__dirname, '../../../examples/league');
  const uriFor = name => require('node:url').pathToFileURL(path.join(dir, name)).href;
  const entry = uriFor('main.qw');
  const unrelated = { uri: uriFor('scratch.qw'), text: 'fn spare() -> int:\n\treturn 0' };
  const doc = name => ({ uri: uriFor(name), text: fs.readFileSync(path.join(dir, name), 'utf8') });
  const rules = doc('cup/rules.qw');
  rules.text = rules.text.replace('= 70)', '= 75)');
  const group = core.diskProject(dir, 'default', uriFor, [doc('main.qw'), rules, unrelated]);
  const index = await core.inspectProject(cli, group, entry);
  assert.deepEqual(group.entries.map(e => e.name), ['default', 'history']);
  assert.equal(group.members.has(unrelated.uri), false);
  assert.equal(group.members.has(uriFor('history.qw')), false);
  assert.deepEqual((await core.projectRun(cli, index, 'test')).failures.map(e => e.line), [7]);
  const spare = await core.inspectProject(cli, group, unrelated.uri);
  assert.equal(spare.functions[0].name, 'spare');
  assert.equal(spare.project, undefined);
  const history = core.diskProject(dir, 'history', uriFor, [doc('history.qw'), rules]);
  const old = await core.inspectProject(cli, history, uriFor('history.qw'));
  assert.equal((await core.projectRun(cli, old, 'test')).failures.length, 0);
});


test('project sessions keep analysis and explicit execution separate', { skip: !cli }, async t => {
  const session = core.projectSession();
  t.after(() => session.dispose());
  const dir = path.resolve(__dirname, '../../../examples/league');
  const uri = name => require('node:url').pathToFileURL(path.join(dir, name)).href;
  const docs = ['main.qw', 'cup/round.qwain', 'cup/rules.qw'].map(name =>
    ({ uri: uri(name), text: fs.readFileSync(path.join(dir, name), 'utf8') }));
  const snapshot = () => core.openProject(docs[0].uri, docs);
  const a = snapshot();
  const first = await session.index.send(cli, a);
  assert.deepEqual(first.reused, []);
  assert.equal(first.passed, undefined);
  assert.equal((await session.tests.send(cli, a)).executed, 7);
  assert.equal((await session.tests.send(cli, a)).executed, 0);
  docs[0].text += '\n# второй проход';
  assert.deepEqual((await session.index.send(cli, snapshot())).reused, ['cup/round.qwain', 'cup/rules.qw']);
  docs[2].text = docs[2].text.replace('= 70)', '= 75)');
  const b = snapshot();
  const after = await session.tests.send(cli, b);
  assert.deepEqual([after.passed, after.executed, after.reused], [4, 4, 3]);
  const pending = session.index.send(cli, b);
  b.controller.abort();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.deepEqual((await session.index.send(cli, snapshot())).reused, []);
  session.dispose();
  assert.equal((await session.tests.send(cli, snapshot())).executed, 7);
});


test('aggregate hover distinguishes an item from the list accepted at a call', { skip: !cli }, async () => {
  const text = fs.readFileSync(path.resolve(__dirname, '../../../examples/total.qw'), 'utf8');
  const index = await core.request(cli, text, 'inspect');
  assert.equal(index.functions[0].aggregate, true);
  assert.equal(core.typeAt(index, 1, 'agg total(value: int) -> int:', 4, 'total'),
    'agg total(value: int) -> int\ntotal(List[int]) -> int');
});
