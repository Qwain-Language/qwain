const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const core = require('../src/core.cjs');
const why = require('../src/why.cjs');
const cli = process.env.QWAIN_BIN;
const boundary = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/boundary.qw'), 'utf8');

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
