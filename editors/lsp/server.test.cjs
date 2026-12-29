'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const path = require('node:path');
const uri = 'untitled:Тариф.qw';
const text = '# 🚀 Тариф\r\nfn fee(total: int) -> int:\r\n\treturn total\r\n\r\nfn bill() -> int:\r\n\treturn fee(50)\r\n';
const rpc = (method, params, id) => ({ jsonrpc: '2.0', method, params, id });
const open = (source = text) => rpc('textDocument/didOpen', { textDocument: { languageId: 'qwain', uri, version: 1, text: source } });
const change = (version, source) => rpc('textDocument/didChange', {
  textDocument: { uri, version }, contentChanges: [{ text: source }]
});
const at = (line, character) => ({ textDocument: { uri }, position: { line, character } });
function frame(packet) {
  const body = Buffer.from(JSON.stringify(packet));
  return Buffer.concat([Buffer.from('Content-Length: ' + body.length + '\r\n\r\n'), body]);
}
function host(t, extra = [], setup) {
  assert.ok(process.env.QWAIN_BIN, 'Set QWAIN_BIN to the absolute path of a local CLI');
  const args = [path.join(__dirname, 'server.cjs'), '--cli', process.env.QWAIN_BIN, ...extra];
  if (setup) args.unshift('-e', '(' + setup + ')(require(' +
    JSON.stringify(require.resolve('../vscode/src/core.cjs')) + ')); require(process.argv[1])');
  const child = spawn(process.execPath, args, { windowsHide: true });
  const exit = once(child, 'exit');
  t.after(() => { if (child.exitCode === null) child.kill(); });
  const output = child.stdout[Symbol.asyncIterator]();
  let buffer = Buffer.alloc(0);
  const write = (...packets) => child.stdin.write(Buffer.concat(packets.map(frame)));
  async function next() {
    for (;;) {
      const end = buffer.indexOf('\r\n\r\n');
      if (end !== -1) {
        const length = Number(buffer.toString('ascii', 0, end).split(': ')[1]);
        const stop = end + 4 + length;
        if (buffer.length >= stop) {
          const message = JSON.parse(buffer.toString('utf8', end + 4, stop));
          buffer = buffer.subarray(stop);
          return message;
        }
      }
      const part = await output.next();
      assert.equal(part.done, false, 'Unexpected end of output');
      buffer = Buffer.concat([buffer, part.value]);
    }
  }
  async function start(capabilities = {}) {
    write(rpc('initialize', { capabilities }, 1), rpc('initialized', {}));
    const msg = await next();
    assert.equal(msg.result.capabilities.textDocumentSync.change, 1);
    assert.equal(msg.result.capabilities.positionEncoding, 'utf-16');
  }
  async function stop() {
    write(rpc('shutdown', null, 99));
    assert.deepEqual(await next(), { jsonrpc: '2.0', id: 99, result: null });
    write(rpc('exit'));
    assert.equal((await exit)[0], 0);
  }
  return { child, write, next, start, stop, exit };
}

test('a contract conflict links both declarations and clears on a compatible edit', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  const source = 'fn make() -> int where result == 10:\n\treturn 10\n' +
    'fn take(n: int) -> int where n > 10:\n\treturn n\nfn request() -> int:\n\treturn take(make())';
  await start({ textDocument: { publishDiagnostics: { relatedInformation: true } } });
  write(open(source));
  const [d] = (await next()).params.diagnostics;
  assert.equal(d.code, 'contract.incompatible');
  assert.equal(d.range.start.line, 5);
  assert.deepEqual(d.relatedInformation.map(i => i.location.range.start.line), [0, 2]);
  write(change(2, source.replace('n > 10', 'n >= 10')));
  assert.deepEqual((await next()).params.diagnostics, []);
  await stop();
});

test('example conflicts link the earlier row and property and clear on edit', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  const source = 'fn fee(total: int) -> int:\n\texamples where nonincreasing(total):\n' +
    '\t\t35 => 0\n\t\t50 => 5\n\treturn 1 // 0';
  await start({ textDocument: { publishDiagnostics: { relatedInformation: true } } });
  write(open(source));
  const [d] = (await next()).params.diagnostics;
  assert.equal(d.code, 'example.conflict');
  assert.equal(d.range.start.line, 3);
  assert.deepEqual(d.relatedInformation.map(i => i.location.range.start.line), [2, 1]);
  assert.ok(d.relatedInformation.every(i => i.location.uri === uri));
  write(change(2, source.replace('50 => 5', '50 => 0')));
  assert.deepEqual((await next()).params.diagnostics, []);
  await stop();
});

test('stdio lifecycle, fragmented Cyrillic, hover, local definition and close', { timeout: 10000 }, async t => {
  const { child, write, next, start, stop } = host(t);
  write(rpc('textDocument/hover', at(2, 9), 0));
  assert.equal((await next()).error.code, -32002);
  await start();
  const data = frame(open());
  const split = data.indexOf(Buffer.from('🚀')) + 1;
  child.stdin.write(data.subarray(0, split));
  await new Promise(resolve => setTimeout(resolve, 20));
  child.stdin.write(data.subarray(split));
  assert.deepEqual((await next()).params, { uri, version: 1, diagnostics: [] });
  write(rpc('textDocument/hover', at(2, 9), 2), rpc('textDocument/definition', at(5, 9), 3));
  assert.equal((await next()).result.contents.value, 'total: int');
  assert.deepEqual((await next()).result, { uri, range: { start: { line: 1, character: 3 }, end: { line: 1, character: 6 } } });
  write(rpc('textDocument/hover', at(0, 3), 4));
  assert.equal((await next()).result, null);
  write(rpc('textDocument/didClose', { textDocument: { uri } }));
  assert.deepEqual((await next()).params.diagnostics, []);
  await stop();
});

test('JSON schema references follow the type until a local shadows it', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  const source = 'type Orders = List[int]\r\n' +
    'fn decode(text: str) -> Result[Orders, str]:\r\n\treturn Orders.from_json(text)\r\n' +
    'fn pick(text: str) -> Result[int, str]:\r\n\tlet Orders = Orders.from_json(text) else return\r\n' +
    '\treturn Ok(Orders[0])\r\n' +
    'fn branch(text: str) -> Result[Orders, str]:\r\n\tif text == "":\r\n' +
    '\t\tlet Orders = [1]\r\n\t\treturn Ok(Orders)\r\n\treturn Orders.from_json(text)\r\n' +
    'type Reader:\r\n\tqty: int\r\n' +
    'fn Reader.from_json(text: str) -> int:\r\n\treturn self.qty\r\n' +
    'fn instance(Orders: Reader) -> int:\r\n\treturn Orders.from_json("x")';
  await start();
  write(open(source));
  assert.deepEqual((await next()).params.diagnostics, []);
  for (const [line, word, pos] of [
    [2, 'Orders.from', [0, 5]], [4, 'Orders.from', [0, 5]], [5, 'Orders[', [4, 5]],
    [9, 'Orders)', [8, 6]], [10, 'Orders.from', [0, 5]], [16, 'Orders.from', [15, 12]],
  ]) {
    const character = source.split('\r\n')[line].indexOf(word);
    write(rpc('textDocument/definition', at(line, character), line + 2));
    const reply = (await next()).result;
    assert.deepEqual(reply?.range.start, { line: pos[0], character: pos[1] });
  }
  await stop();
});

test('line reducers have definitions, checked renames and precise effect diagnostics', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  const source = '# 🚀\r\nfn add(total: int, line: str) -> Result[int, IoError]:\r\n\treturn Ok(total + 1)\r\n' +
    'fn main() -> Result[Unit, IoError] uses [files.read, files.create]:\r\n' +
    '\tlet total = runtime.files.fold_lines("missing.txt", 0, add) else return\r\n' +
    '\treturn runtime.files.create("sum.txt", "{total}")\r\n';
  const pos = at(4, source.split('\r\n')[4].indexOf('add)'));
  await start();
  write(open(source));
  assert.deepEqual((await next()).params.diagnostics, []);
  write(rpc('textDocument/definition', pos, 2));
  assert.deepEqual((await next()).result.range.start, { line: 1, character: 3 });
  write(rpc('textDocument/hover', pos, 3));
  assert.match((await next()).result.contents.value, /^add\(total: int, line: str\)/);
  for (const [line, method, effect] of [[4, 'fold_lines', 'files.read'], [5, 'create', 'files.create']]) {
    write(rpc('textDocument/hover', at(line, source.split('\r\n')[line].indexOf(method)), line));
    assert.ok((await next()).result.contents.value.includes(effect));
  }
  write(rpc('textDocument/rename', { ...pos, newName: 'count' }, 6));
  const [changeSet] = (await next()).result.documentChanges;
  assert.deepEqual(changeSet.edits.map(edit => [edit.range.start.line, edit.newText]), [[1, 'count'], [4, 'count']]);
  write(change(2, source.replace(', files.create', '')));
  const [denied] = (await next()).params.diagnostics;
  assert.equal(denied.code, 'effect.denied');
  assert.equal(denied.range.start.line, 5);
  assert.match(denied.message, /files\.create.*uses/);
  write(change(3, source.replace('line: str', 'line: int')));
  const [signature] = (await next()).params.diagnostics;
  assert.equal(signature.code, 'stream.signature');
  assert.match(signature.message, /add\(state: int, line: str\)/);
  write(change(4, source.replace('0, add)', '0, add(0, "x"))')));
  const [reducer] = (await next()).params.diagnostics;
  assert.equal(reducer.code, 'stream.reducer');
  assert.match(reducer.message, /function name/);
  await stop();
});

test('edit, loop and unpacked names point to the right declaration in a CRLF buffer', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  const lines = [
    '# 🚀', 'fn update(xs: List[int], index: int) -> List[int]:', '\tvar items = xs',
    '\tedit items[index] as cell:', '\t\tcell = cell + 1', '\telse:', '\t\treturn xs', '\treturn items', '',
    'fn weighted(marks: List[int]) -> int:', '\tvar total = 0', '\tfor position, mark in 1.., marks:',
    '\t\ttotal = total + position * mark', '\treturn total', '',
    'fn tail(xs: List[int]) -> List[int]:', '\tlet _, ..rest = xs else return []', '\treturn rest'
  ];
  await start();
  write(open(lines.join('\r\n')));
  assert.deepEqual((await next()).params.diagnostics, []);
  let id = 1;
  for (const [name, definition, use, replacement, occurrences] of [
    ['cell', 3, 4, 'item', 3], ['position', 11, 12, 'weight', 2],
    ['mark', 11, 12, 'score', 2], ['marks', 9, 11, 'scores', 2], ['rest', 16, 17, 'remaining', 2]
  ]) {
    const pos = at(use, lines[use].lastIndexOf(name));
    write(rpc('textDocument/definition', pos, ++id));
    assert.deepEqual((await next()).result.range.start, { line: definition, character: lines[definition].indexOf(name) });
    write(rpc('textDocument/references', { ...pos, context: { includeDeclaration: true } }, ++id));
    const refs = (await next()).result;
    assert.equal(refs.length, occurrences);
    write(rpc('textDocument/rename', { ...pos, newName: replacement }, ++id));
    const [set] = (await next()).result.documentChanges;
    assert.deepEqual(set.edits, refs.map(r => ({ range: r.range, newText: replacement })));
  }
  await stop();
});

test('record origins and versioned quick fixes use physical UTF-16 ranges', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  await start();
  const source = '# 🚀\r\ntype Data:\r\n\tid: int\r\ntype Row:\r\n\tid: int\r\n\tline: int\r\n\tlabel: str\r\n' +
    'fn attach(d: Data, line: int) -> Row:\r\n\treturn Row(..d, +label: "🔥, .line",\r\n\t\t+line) # ..d\r\n';
  write(open(source));
  assert.deepEqual((await next()).params.diagnostics, []);
  write(rpc('textDocument/hover', at(8, 12), 2));
  const origin = (await next()).result;
  assert.equal(origin.contents.value, 'Row\n  id    ← d.id\n  line  ← line\n  label ← "🔥, .line"');
  assert.deepEqual(origin.range, { start: { line: 8, character: 12 }, end: { line: 8, character: 15 } });
  write(change(2, source.replace('+line)', '.line)')));
  const [problem] = (await next()).params.diagnostics;
  assert.equal(problem.code, 'call.add_required');
  assert.deepEqual(problem.range, { start: { line: 9, character: 2 }, end: { line: 9, character: 7 } });
  const ask = id => rpc('textDocument/codeAction', {
    textDocument: { uri }, range: problem.range, context: { diagnostics: [problem] }
  }, id);
  write(ask(3));
  const [fix] = (await next()).result;
  assert.deepEqual(fix.edit.documentChanges, [{ textDocument: { uri, version: 2 },
    edits: [{ range: problem.range, newText: '+line' }] }]);
  write(change(3, source.replace('type Row:', '\tline: int\r\ntype Row:')));
  assert.equal((await next()).params.diagnostics[0].code, 'call.field_exists');
  write(ask(4));
  assert.deepEqual((await next()).result, []);
  await stop();
});

test('references and rename preserve field names and reject a collision or stale request', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  await start();
  const src = '# 🚀\r\ntype Data:\r\n\tid: int\r\ntype Row:\r\n\tid: int\r\n\tteam: str\r\n' +
    'fn add(d: Data, team: str) -> Row:\r\n\treturn Row(..d, +team) # team\r\n';
  write(open(src));
  assert.deepEqual((await next()).params.diagnostics, []);
  const pos = at(7, 18);
  write(rpc('textDocument/definition', pos, 2));
  assert.deepEqual((await next()).result.range.start, { line: 6, character: 16 });
  write(rpc('textDocument/references', { ...pos, context: { includeDeclaration: true } }, 3));
  assert.equal((await next()).result.length, 2);
  write(rpc('textDocument/prepareRename', pos, 4));
  assert.deepEqual((await next()).result.start, { line: 7, character: 18 });
  const rename = (newName, id) => rpc('textDocument/rename', { ...pos, newName }, id);
  write(rename('club', 5));
  const [changeSet] = (await next()).result.documentChanges;
  assert.deepEqual(changeSet.textDocument, { uri, version: 1 });
  assert.deepEqual(changeSet.edits.map(e => e.newText), ['club', 'team: club']);
  write(rename('d', 6));
  assert.equal((await next()).error.code, -32803);
  write(rename('club', 7), change(2, src + '# later'));
  assert.equal((await next()).error.code, -32801);
  assert.equal((await next()).params.version, 2);
  await stop();
});

test('cancel interrupts a running rename and the next one can start immediately', { timeout: 10000 }, async t => {
  const { child, start, write, next, stop } = host(t, [], core => {
    const rename = core.rename;
    core.rename = (...args) => new Promise((_, reject) => {
      core.rename = rename;
      args.at(-1).addEventListener('abort', () => {
        process.stderr.write('aborted');
        reject(new Error('cancelled'));
      });
      process.stderr.write('started');
    });
  });
  await start();
  write(open());
  assert.deepEqual((await next()).params.diagnostics, []);
  const rename = id => rpc('textDocument/rename', { ...at(2, 9), newName: 'price' }, id);
  const started = once(child.stderr, 'data');
  write(rename(2));
  assert.equal(String((await started)[0]), 'started');
  const aborted = once(child.stderr, 'data');
  write(rpc('$/cancelRequest', { id: 2 }), rename(3));
  assert.equal((await next()).error.code, -32800);
  assert.equal(String((await aborted)[0]), 'aborted');
  const result = await next();
  assert.equal(result.id, 3);
  assert.equal(result.result.documentChanges[0].edits.length, 2);
  await stop();
});

test('EOF interrupts a pending manifest load before a project session can start', { timeout: 5000 }, async t => {
  const { child, start, write, exit } = host(t, ['--project', __dirname], core => {
    const disk = core.diskProject;
    core.diskProject = (...args) => {
      const group = disk(...args);
      group.load = () => new Promise((_, reject) => {
        const timer = setTimeout(() => process.exit(2), 3000);
        group.controller.signal.addEventListener('abort', () => {
          clearTimeout(timer);
          reject(new Error('closed'));
        });
        process.stderr.write('loading');
      });
      return group;
    };
  });
  await start();
  const packet = open();
  packet.params.textDocument.uri = require('node:url').pathToFileURL(path.join(__dirname, 'main.qw')).href;
  const loading = once(child.stderr, 'data');
  write(packet);
  assert.equal(String((await loading)[0]), 'loading');
  child.stdin.end();
  assert.equal((await exit)[0], 0);
});

test('a change to the source type points to the conflicting addition', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  await start();
  const src = 'type Data:\n\tid: int\ntype Row:\n\tid: int\n\tline: int\n' +
    'fn attach(d: Data, line: int) -> Row:\n\tlet row: Row\n\t\t..d\n\t\t+line\n\treturn row\n';
  write(open(src));
  assert.deepEqual((await next()).params.diagnostics, []);
  write(change(2, src.replace('type Row:', '\tline: int\ntype Row:')));
  const [d] = (await next()).params.diagnostics;
  assert.equal(d.code, 'call.field_exists');
  assert.deepEqual(d.range, { start: { line: 9, character: 2 }, end: { line: 9, character: 7 } });
  write(change(3, src));
  assert.deepEqual((await next()).params.diagnostics, []);
  await stop();
});

test('outdated, cancelled and superseded requests cannot replace new diagnostics', { timeout: 10000 }, async t => {
  const { write, next, start, stop } = host(t);
  await start();
  write(open(), rpc('textDocument/hover', at(2, 9), 2), rpc('$/cancelRequest', { id: 2 }),
    rpc('textDocument/definition', at(5, 9), 3), change(3, text.replace('return total', 'return true')), change(2, text));
  assert.equal((await next()).error.code, -32800);
  assert.equal((await next()).error.code, -32801);
  const message = await next();
  assert.equal(message.params.version, 3);
  assert.equal(message.params.diagnostics[0].range.start.line, 2);
  assert.equal(message.params.diagnostics[0].code, 'type.expected');
  write(change(4, 'x'.repeat(65537)));
  assert.equal((await next()).params.diagnostics[0].code, 'limit.source');
  write(change(5, text));
  assert.deepEqual((await next()).params, { uri, version: 5, diagnostics: [] });
  write(rpc('workspace/executeCommand', { command: 'test' }, 4));
  assert.equal((await next()).error.code, -32601);
  await stop();
});

test('invalid length closes the server without starting a CLI', { timeout: 5000 }, async t => {
  const { child, exit } = host(t);
  child.stdin.write('Content-Length: 1048577\r\n\r\n');
  assert.equal((await exit)[0], 1);
});

test('project lookup follows imports, cancels stale work and forgets closed buffers', { timeout: 10000 }, async t => {
  const { write, next, stop } = host(t);
  const entry = 'file:///league/main.qw', lib = 'file:///league/cup/fee.qwain';
  const create = (uri, text) => rpc('textDocument/didOpen', { textDocument: { languageId: 'qwain', uri, version: 1, text } });
  const point = (uri, line, character) => ({ textDocument: { uri }, position: { line, character } });
  const source = '# 🚀\r\nimport cup.fee.price\r\nfn bill(n: int) -> int:\r\n\treturn price(n)\r\n';
  const module = 'pub fn price(n: int) -> int:\n\treturn n\n';
  const go = n => rpc('textDocument/definition', point(entry, 3, 10), n);
  write(rpc('initialize', { initializationOptions: { qwainEntry: entry } }, 1));
  assert.equal((await next()).id, 1);
  write(create(entry, source), create(lib, module));
  for (let i=0; i<2; ++i) assert.deepEqual((await next()).params.diagnostics, []);
  write(go(2));
  assert.deepEqual((await next()).result, { uri: lib, range: { start: { line: 0, character: 7 }, end: { line: 0, character: 12 } } });
  write(rpc('textDocument/references', { ...point(lib, 0, 9), context: { includeDeclaration: false } }, 3));
  assert.deepEqual((await next()).result.map(r => [r.uri,r.range.start.line]), [[entry,1],[entry,3]]);
  write(rpc('textDocument/hover', point(entry, 1, 16), 4));
  assert.match((await next()).result.contents.value, /price\(n: int\) -> int\ncup\/fee.qwain:1/);
  write(rpc('textDocument/prepareRename', point(entry, 3, 10), 5));
  assert.equal((await next()).result, null);
  const edit = (version,text) => rpc('textDocument/didChange', { textDocument: { uri: lib, version }, contentChanges: [{ text }] });
  write(edit(2, '# changed\n' + module), go(6), edit(3, '# first\n# second\n' + module));
  assert.equal((await next()).error.code, -32801);
  for (let i=0; i<2; ++i) assert.deepEqual((await next()).params.diagnostics, []);
  write(go(7));
  assert.equal((await next()).result.range.start.line, 2);
  write(rpc('textDocument/didClose', { textDocument: { uri: lib } }));
  assert.deepEqual((await next()).params.diagnostics, []);
  assert.equal((await next()).params.diagnostics[0].code, 'import.unknown');
  write(go(8));
  assert.equal((await next()).result, null);
  await stop();
});

test('explicit manifest resolves closed files and invalidates on a disk event', { timeout: 12000 }, async t => {
  const fs = require('node:fs');
  const { pathToFileURL } = require('node:url');
  const root = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'qwain folder-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const main = path.join(root, 'src', 'main.qw'), rules = path.join(root, 'rules.qw');
  fs.mkdirSync(path.dirname(main));
  fs.writeFileSync(path.join(root, 'qwain.toml'), "[project]\nentry = 'other.qw'\nmodules = ['rules.qw']\n[entries]\napp = 'src/main.qw'\n");
  const source = 'import rules.price\nfn bill() -> int:\n\treturn price(7)';
  const lib = 'pub fn price(n: int) -> int:\n\treturn n\n';
  fs.writeFileSync(main, 'invalid on disk');
  fs.writeFileSync(rules, lib);
  // A Windows client can encode the drive differently from pathToFileURL.
  const entry = pathToFileURL(main).href.replace(/^file:\/\/\/([a-z]):\//i,
    (_, drive) => 'file:///' + drive.toLowerCase() + '%3A/');
  const target = pathToFileURL(rules).href;
  const { write, next, start, stop } = host(t, ['--project', root, '--entry', 'app']);
  const go = id => rpc('textDocument/definition', {
    textDocument: { uri: entry }, position: { line: 2, character: 9 }
  }, id);
  const put = (uri, text) => rpc('textDocument/didOpen', { textDocument: { uri, text, version: 1, languageId: 'qwain' } });
  await start();
  write(put(entry, source));
  assert.deepEqual((await next()).params.diagnostics, []);
  write(go(2));
  assert.deepEqual((await next()).result, { uri: target,
    range: { start: { line: 0, character: 7 }, end: { line: 0, character: 12 } } });
  fs.writeFileSync(rules, '# new\n' + lib);
  write(rpc('workspace/didChangeWatchedFiles', { changes: [{ uri: target, type: 2 }] }));
  assert.deepEqual((await next()).params.diagnostics, []);
  write(go(3));
  assert.equal((await next()).result.range.start.line, 1);
  write(put(target, '# a\n# b\n' + lib));
  for (let i=0; i<2; ++i) assert.deepEqual((await next()).params.diagnostics, []);
  write(go(4));
  assert.equal((await next()).result.range.start.line, 2);
  write(rpc('textDocument/didClose', { textDocument: { uri: target } }));
  for (let i=0; i<2; ++i) assert.deepEqual((await next()).params.diagnostics, []);
  write(go(5));
  assert.equal((await next()).result.range.start.line, 1);
  await stop();
});

test('a project never restores on open and rereads the lock on a watched change', { timeout: 15000 }, async t => {
  const fs = require('node:fs');
  const { pathToFileURL } = require('node:url');
  const root = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'qwain-pinned-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const example = path.resolve(__dirname, '../../examples/postage');
  for (const file of ['main.qw', 'offer.qw', 'qwain.toml', 'qwain.lock', 'packages']) {
    fs.cpSync(path.join(example, file), path.join(root, file), { recursive: true });
  }
  const main = path.join(root, 'main.qw');
  const lock = path.join(root, 'qwain.lock');
  const { write, next, start, stop } = host(t, ['--project', root]);
  const reload = () => write(rpc('workspace/didChangeWatchedFiles', {
    changes: [{ uri: pathToFileURL(lock).href, type: 2 }]
  }));
  await start();
  write(rpc('textDocument/didOpen', { textDocument: {
    uri: pathToFileURL(main).href, text: fs.readFileSync(main, 'utf8'), languageId: 'qwain', version: 1
  } }));
  assert.match(JSON.stringify((await next()).params.diagnostics), /deps\.missing|deps restore/);
  assert.equal(fs.existsSync(path.join(root, 'vendor')), false);
  require('node:child_process').execFileSync(process.env.QWAIN_BIN, ['deps', 'restore'], {
    cwd: root, windowsHide: true
  });
  reload();
  assert.deepEqual((await next()).params.diagnostics, []);
  fs.appendFileSync(lock, 'unexpected\n');
  reload();
  assert.match(JSON.stringify((await next()).params.diagnostics), /deps\.lock_extra/);
  await stop();
});
