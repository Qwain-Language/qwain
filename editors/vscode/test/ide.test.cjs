const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const core = require('../src/core.cjs');
const why = require('../src/why.cjs');
const { findGaps, gapEdit } = require('../src/gaps.cjs');
const cli = process.env.QWAIN_BIN;
const boundary = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/boundary.qw'), 'utf8');

test('changing a rule updates the diagnosis for a call through a shipment alias', { skip: !cli }, async () => {
  const file = path.resolve(__dirname, '../../../examples/shop/supply.qw');
  const source = fs.readFileSync(file, 'utf8').replace('fill_juice(order)', 'fill_milk(order)');
  await assert.rejects(core.request(cli, source, 'inspect'), e => {
    const problem = core.diagnostic(e.message);
    assert.equal(problem.code, 'contract.incompatible');
    const lines = source.split('\n');
    const related = core.relatedLocations(problem, null, lines.length);
    assert.deepEqual(related.map(r => lines[r.line].split('(')[0]), ['fn ambient', 'fn fill_milk']);
    return true;
  });
  await core.request(cli, source.replace('2..=6', '2..=20'), 'inspect');
});

test('a call diagnostic points to both contract declarations in the same snapshot', { skip: !cli }, async () => {
  const file = path.resolve(__dirname, '../../../examples/shop/factory.qw');
  const source = fs.readFileSync(file, 'utf8').replace('fill(order_b())', 'fill(order_a())');
  await assert.rejects(core.request(cli, source, 'inspect'), e => {
    const problem = core.diagnostic(e.message);
    assert.equal(problem.code, 'contract.incompatible');
    assert.match(problem.message, /No output meets both contracts.*Milk.*Juice/);
    assert.deepEqual(core.relatedLocations(problem, null, source.split('\n').length).map(r => r.line), [9, 25]);
    assert.deepEqual(core.relatedLocations(problem, null, 25), []);
    return true;
  });
});

test('check, test, gaps and inspection agree on both conflicting rows without running code', { skip: !cli }, async t => {
  const { spawnSync } = require('node:child_process');
  const dir = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'qwain-properties-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'vote.qwain');
  const source = 'fn vote(x: int, y: int) -> int:\r\n\texamples where symmetric(x, y):\r\n' +
    '\t\t(7, 3) => 1\r\n\t\t(3, 7) => 0\r\n\treturn 1 // 0\r\n';
  fs.writeFileSync(file, source);
  const run = (...args) => spawnSync(cli, args, { encoding: 'utf8' });
  assert.match(run('check', file).stderr, /4 example\.conflict vote .*L3 .*L4 /);
  const expected = {
    function: 'vote', property: 'symmetric(x, y)', propertyLine: 2, lines: [3, 4],
    examples: ['(7, 3) => 1', '(3, 7) => 0'], reason: 'Swapping these arguments must preserve the result.'
  };
  for (const args of [['check', file], ['test', file, '--typed'], ['gaps', file, 'vote']]) {
    const result = run(...args, '--json');
    assert.equal(result.status, 2, result.stderr);
    const reply = JSON.parse(result.stdout);
    assert.deepEqual(reply.conflict, expected);
    assert.match(reply.error, /example\.conflict/);
    assert.ok(!reply.error.includes('runtime.'));
  }
  await assert.rejects(core.request(cli, source, 'inspect'), e => {
    assert.deepEqual(e.conflict, expected);
    const problem = core.diagnostic(e.message);
    assert.equal(problem.code, 'example.conflict');
    assert.deepEqual(core.relatedLocations(problem, e.conflict, 5).map(x => x.line), [2, 1]);
    return true;
  });
  assert.equal(fs.readFileSync(file, 'utf8'), source);
  const corrected = source.replace('=> 0', '=> 1');
  fs.writeFileSync(file, corrected);
  assert.deepEqual(JSON.parse(run('check', file, '--json').stdout), { schema: 'qwain.check.v1', functions: 1 });
  const index = await core.request(cli, corrected, 'inspect');
  assert.deepEqual(index.diagnostics, []);
  const hit = core.symbolAt(index, corrected, { line: 1, character: corrected.split('\r\n')[1].indexOf('(x') + 1 });
  assert.equal(hit.symbol.name, 'x');
});

test('gaps asks the same unanswered question in the CLI and both editor modes', { skip: !cli }, async () => {
  const { spawnSync } = require('node:child_process');
  const cart = path.resolve(__dirname, '../../../examples/shop/cart.qw');
  const text = fs.readFileSync(cart, 'utf8');
  const uri = 'file:///demo/cart.qw';
  const inspect = await core.request(cli, text, 'inspect');
  assert.equal(inspect.functions[0].canFindGaps, true);
  const report = await core.request(cli, text, 'gaps', 'shipping');
  assert.equal(report.schema, 'qwain.gaps.v1');
  assert.equal(report.function, 'shipping');
  assert.deepEqual(report.questions.map(q => q.example), ['50 => ?']);
  assert.deepEqual(Object.keys(report.questions[0]).sort(), ['example', 'inputs', 'kind', 'line', 'reason']);
  const group = core.openProject(uri, [{ uri, text }]);
  const index = await core.inspectProject(cli, group, uri);
  assert.equal(index.functions[0].canFindGaps, true);
  assert.deepEqual(await core.projectRun(cli, index, 'gaps', 'shipping'), report);
  const command = (...args) => spawnSync(cli, ['gaps', ...args], { encoding: 'utf8' });
  assert.deepEqual(JSON.parse(command(cart, 'shipping', '--json').stdout), report);
  assert.match(command(cart, 'shipping').stdout, /50 => \?/);
  assert.equal(command(cart, 'shipping', '--out', 'other').status, 2);
  assert.equal(fs.readFileSync(cart, 'utf8'), text);
  const failure = command(path.join(path.dirname(cart), 'boundary.qw'), 'shipping', '--json');
  assert.equal(failure.status, 2);
  assert.match(JSON.parse(failure.stdout).error, /gaps\.failing_example/);
  await assert.rejects(core.request(cli, boundary, 'gaps', 'shipping'), /gaps\.failing_example/);
  await assert.rejects(core.request(cli, text, 'gaps', 'shipping\nother'));
});

test('one recording serves all Why views and keeps the selected path distinct', { skip: !cli }, async () => {
  const source = 'fn f(x: int) -> int:\n\tlet unused = x + 1\n\tif x > 2:\n\t\treturn x\n\treturn 0';
  const report = await core.request(cli, source, 'views', 'f(3)');
  assert.equal(report.view, 'trace');
  assert.equal(report.recorded, report.steps.length);
  assert.deepEqual(report.selected, (await core.request(cli, source, 'call', 'f(3)')).steps.map(s => s.id));
  assert.equal(report.decisions.length, 1);
  const dead = report.steps.find(s => s.name === 'unused');
  assert.ok(dead && !report.selected.includes(dead.id));
  const { html } = why.render(report);
  for (const name of ['Summary', 'Layers', 'Trace']) assert.ok(html.includes('data-tab="' + name + '"'));
  assert.match(html, /outside result/);
  assert.ok(html.includes('data-jump="0-' + report.decisions[0] + '"'));
  assert.ok(html.includes('id="s0-' + report.decisions[0] + '"'));
});

test('a long loop opens at the result and links straight to its last update', { skip: !cli }, async () => {
  const source = 'fn total(n: int) -> int:\n\tvar x = 0\n\tfor i in 0..n:\n\t\tx = x + 1\n\treturn x';
  const report = await core.request(cli, source, 'views', 'total(400)');
  assert.equal(report.recorded, 403);
  assert.deepEqual(report.overview, [398, 399, 400, 401, 402, 403]);
  const { page } = why.render(report);
  const summary = page({ side: 0, tab: 'Summary' }).page.html;
  assert.match(summary, /data-jump="0-403"[\s\S]+data-jump="0-402"/);
  assert.match(page({ side: 0, tab: 'Trace', focus: 402 }).page.html, /id="s0-402"/);
  const { overview, ...older } = report;
  assert.match(why.render(older).html, /data-jump="0-403"/);
});

test('long traces link late decisions and reject incomplete recordings', { skip: !cli }, async () => {
  const source = 'fn last(n: int) -> int:\n\tvar x = 0\n\tfor i in 0..n:\n\t\tx = x + 1\n\tif x >= 160:\n\t\treturn 1\n\treturn 0';
  const pair = await core.request(cli, source, 'compare', ['last(150)', 'last(180)']);
  const { html, page } = why.render(pair);
  for (const [side, event] of [pair.decision.left, pair.decision.right].entries()) {
    assert.ok(event.id > 128);
    assert.ok(html.includes('data-jump="' + side + '-' + event.id + '"'));
    assert.ok(!html.includes('id="s' + side + '-' + event.id + '"'));
    const reply = page({ side, tab: 'Trace', focus: event.id });
    assert.ok(reply.page.html.includes('id="s' + side + '-' + event.id + '"'));
  }
  await assert.rejects(core.request(cli, source, 'views', 'last(9000)'), /why\.incomplete_trace/);
});

test('a large comparison pages both recordings and retains source addresses', { skip: !cli }, async () => {
  const source = 'fn long_test_case(n: int) -> int:\n\tvar long_total = 0\n\tfor i in 0..n:\n' +
    '\t\tlong_total = long_total + 1\n\tif long_total >= 8000:\n\t\treturn 1\n\treturn 0';
  const pair = await core.request(cli, source, 'compare', ['long_test_case(7999)', 'long_test_case(8000)']);
  assert.ok(Buffer.byteLength(JSON.stringify(pair)) > 4 * 1024 * 1024);
  const { html, page } = why.render(pair);
  assert.ok(Buffer.byteLength(html) < 200 * 1024);
  assert.equal(html.match(/<li /g).length, 200);
  for (const [side, call] of [pair.left, pair.right].entries()) {
    const focus = call.roots[0];
    const last = page({ side, tab: 'Trace', focus }).page;
    assert.ok(last.html.includes('id="s' + side + '-' + focus + '"'));
    const index = (side ? pair.left.steps.length : 0) + call.steps.findIndex(s => s.id === focus);
    assert.ok(last.html.includes('data-index="' + index + '"'));
    assert.ok(last.html.includes('data-start="7900">Previous'));
    const layer = page({ side, tab: 'Layers', start: 8000 }).page;
    assert.ok(layer.html.includes('data-jump="' + side + '-' + focus + '"'));
  }
});

test('a checked answer still needs an explicit click on the same buffer', { skip: !cli }, async () => {
  const source = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/cart.qw'), 'utf8');
  const index = await core.request(cli, source, 'inspect');
  for (const action of ['cancel', 'stale', 'copy', 'pinned', 'accept', 'custom']) {
    let current = true, edits = [], copied;
    const doc = { lineAt: n => ({ range: { start: n } }) };
    const window = {
      showQuickPick: async (choices, opts) => opts.title.includes('inputs tried') && action === 'custom' ?
        choices.at(-2) : opts.title.includes('inputs tried') && action === 'copy' ? choices.at(-1) : choices[0],
      showInputBox: async opts => {
        if (!opts.validateInput) return '51';
        assert.match(opts.title, /5[01] => \?$/);
        assert.ok(opts.validateInput('3 + 2'));
        return '0';
      },
      showInformationMessage: async (label, opts, button) => {
        assert.match(label, /5[01] => 0$/);
        assert.ok(opts.modal && opts.detail.includes('passes'));
        assert.equal(button, 'Add Example');
        if (action === 'stale') current = false;
        if (action !== 'cancel') return button;
      },
      showTextDocument: async () => ({ document: doc, edit: async fn => {
        fn({ insert: (...args) => edits.push(args) });
        return true;
      } }),
      setStatusBarMessage() {}
    };
    const env = { clipboard: { writeText: async text => { copied = text; } } };
    const run = (mode, arg) => core.request(cli, source, mode, arg);
    const assertCurrent = () => { if (!current) throw new Error(core.stale); };
    const view = action === 'pinned' ? { ...index, project: { path: 'cart.qw', pinned: new Set(['cart.qw']) } } : index;
    const call = findGaps({ window, env }, { doc, source, index: view }, { run, assertCurrent, cli: () => cli });
    if (action === 'stale') await assert.rejects(call, { message: core.stale });
    else await call;
    assert.equal(copied, ['pinned', 'copy'].includes(action) ? '50 => ?' : undefined);
    const expected = action === 'custom' ? '51' : '50';
    assert.deepEqual(edits, ['accept', 'custom'].includes(action) ? [[4, '\t\t' + expected + ' => 0\n']] : []);
  }
});

test('the editor caps both single and paired replies independently of recording limits', { skip: !cli }, async () => {
  const source = 'fn compare_labels(n: int, left: str, right: str) -> bool:\n\tvar same = false\n' +
    '\tfor i in 0..8000:\n\t\tsame = left == right\n\treturn same';
  const label = '\\n'.repeat(128);
  const call = 'compare_labels(1,"' + label + '","' + label + '")';
  await assert.rejects(core.request(cli, source, 'views', call), /4 MiB editor limit/);
  await assert.rejects(core.request(cli, source, 'compare', [call, call]), /8 MiB editor limit/);
});

test('Why pages escape late events, preserve layers and filter before slicing', () => {
  const steps = Array.from({ length: 305 }, (_, i) => ({
    id: i + 1, line: 42, function: 'sum', action: 'assign', name: 'total', data: i ? [i] : [], control: [],
    value: i === 201 ? '</b><img src=x>' : i
  }));
  const ids = steps.map(s => s.id);
  const panel = why.render({ function: 'sum', status: 'observed', inputs: [], steps,
    selected: ids.filter(n => n % 2 === 0), layers: [ids.slice(0, 150), ids.slice(150)], decisions: ids });
  const query = { side: 0, tab: 'Trace', start: 100, filtered: true };
  const next = panel.page(query);
  assert.ok(panel.html.includes('nonce="' + next.channel + '"'));
  assert.match(next.page.html, /Events 101–152 of 152/);
  assert.match(next.page.html, /id="s0-202"[\s\S]+data-index="201"/);
  assert.match(next.page.html, /data-jump="0-201"/);
  assert.doesNotMatch(next.page.html, /<img|outside result/);
  assert.match(next.page.html, /&lt;img/);
  const outside = panel.page({ ...query, focus: 201 }).page;
  assert.equal(outside.filtered, false);
  assert.match(outside.html, /id="s0-201"/);
  const layers = panel.page({ side: 0, tab: 'Layers', start: 100 }).page;
  assert.match(layers.html, /<span>1<\/span>[\s\S]+data-jump="0-150"[\s\S]+<span>2<\/span>[\s\S]+data-jump="0-151"/);
  assert.match(panel.page({ side: 0, tab: 'Summary', start: 300 }).page.html, /data-jump="0-305"/);
  for (const change of [{ side: 1 }, { side: '0' }, { tab: 'Compare' }, { tab: 'constructor' },
    { start: 99 }, { start: -100 }, { start: 200 }, { filtered: 'true' }, { focus: 999 }, { focus: '<img>' }]) {
    assert.equal(panel.page({ ...query, ...change }), undefined);
  }
});

test('comparison keeps separate event and source addresses and exact examples', { skip: !cli }, async () => {
  const report = await core.request(cli, boundary, 'compare', ['@4', 'shipping(51)']);
  assert.equal(report.left.status, 'failed');
  assert.equal(report.left.example.line, 4);
  assert.equal(report.right.status, 'observed');
  assert.equal(report.changed, true);
  assert.equal(report.decision.left.value, false);
  assert.equal(report.decision.right.value, true);
  const { html } = why.render(report);
  assert.match(html, /First differing decision/);
  assert.match(html, /Changed input previews/);
  assert.doesNotMatch(html, /Preview fix/);
  for (const [index, side] of [report.left, report.right].entries()) {
    for (const step of side.steps) assert.ok(html.includes('id="s' + index + '-' + step.id + '"'));
  }
  assert.ok(html.includes('data-index="' + report.left.steps.length + '"'));
  const same = await core.request(cli, boundary, 'compare', ['@3', '@4']);
  assert.equal(same.changed, false);
  assert.match(why.render(same).html, /Same outcome/);
  for (const arg of [['@3'], ['@3', ''], ['@4', 'x\nignored'], ['a\0', 'b'], ['x','я'.repeat(2049)]]) {
    await assert.rejects(core.request(cli, boundary, 'compare', arg), /why.query/);
  }
  await assert.rejects(core.request(cli, boundary, 'compare', ['@1','@4']), /example.unknown/);
});

test('comparison escapes text in both calls and preserves large inputs', { skip: !cli }, async () => {
  const source = 'fn f(x: int, text: str) -> str:\n\treturn text';
  const pair = await core.request(cli, source, 'compare',
    ['f(9223372036854775807,"</button><img src=x>")', 'f(1,"</script><script>alert(1)</script>")']);
  const { html } = why.render(pair);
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
  assert.match(why.render(pair).html, /Try only b/);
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

function extensionHost(t, doc, { workspace, window, commands, diagnostics, ...api } = {}) {
  const handlers = new Map(), messages = [];
  const noop = () => {};
  let lenses, opened, changed;
  const vscode = {
    workspace: {
      isTrusted: false, textDocuments: [doc], getConfiguration: assert.fail,
      createFileSystemWatcher: () => ({ onDidCreate: noop, onDidChange: noop, onDidDelete: noop }),
      onDidChangeWorkspaceFolders: noop, onDidCloseTextDocument: noop,
      onDidOpenTextDocument: callback => { opened = callback; },
      onDidChangeTextDocument: callback => { changed = callback; },
      onDidGrantWorkspaceTrust: noop, onDidChangeConfiguration: noop, registerTextDocumentContentProvider: noop,
      ...workspace
    },
    languages: {
      match: () => 1, createDiagnosticCollection: () => diagnostics || ({ delete: noop, set: noop }),
      registerDefinitionProvider: noop, registerReferenceProvider: noop, registerDocumentSymbolProvider: noop,
      registerRenameProvider: noop, registerHoverProvider: noop, registerCodeActionsProvider: noop,
      registerCodeLensProvider: (_, provider) => { lenses = provider; }
    },
    commands: { registerCommand: (id, handler) => handlers.set(id, handler), ...commands },
    window: {
      showErrorMessage: message => messages.push(message),
      withProgress: (_, run) => run({}, { onCancellationRequested: () => ({ dispose: noop }) }),
      ...window
    },
    ProgressLocation: { Notification: 15 },
    EventEmitter: class { fire() {} }, CodeActionKind: { QuickFix: 'quickfix' }, ...api
  };
  const filename = require.resolve('../src/extension.cjs');
  const localRequire = require('node:module').createRequire(filename);
  const extension = {};
  require('node:vm').runInNewContext(fs.readFileSync(filename, 'utf8'), {
    module: extension, require: name => name === 'vscode' ? vscode : localRequire(name), AbortController, setTimeout, clearTimeout
  }, { filename });
  const subscriptions = [];
  t.after(() => { for (const sub of subscriptions) sub?.dispose?.(); });
  extension.exports.activate({ subscriptions });
  return { handlers, messages, lenses, opened, changed };
}

test('Restricted Mode skips analysis and blocks every extension command before reading the CLI setting', async t => {
  const manifest = require('../package.json');
  const trust = manifest.capabilities.untrustedWorkspaces;
  assert.equal(trust.supported, 'limited');
  assert.deepEqual(trust.restrictedConfigurations, ['qwain.cliPath']);
  const doc = { uri: 'untitled:stream.qw', languageId: 'qwain', getText: assert.fail };
  const { handlers, messages, lenses, changed } = extensionHost(t, doc);
  changed({ document: doc, contentChanges: [{}] });
  assert.equal(lenses.provideCodeLenses(doc).length, 0);
  for (const { command } of manifest.contributes.commands) assert.ok(handlers.has(command));
  for (const run of handlers.values()) await run();
  assert.equal(messages.length, handlers.size);
  for (const message of messages) assert.match(message, /require a trusted workspace/);
});

test('a command link cannot approve a package, supply an answer or choose where to write', { skip: !cli }, async t => {
  const { pathToFileURL } = require('node:url');
  const { root } = require('./postage.cjs')(t);
  const local = fsPath => ({ fsPath, scheme: 'file', toString: () => pathToFileURL(fsPath).href });
  const folder = { uri: local(root) };
  const dialogs = [];
  const { handlers, messages } = extensionHost(t, undefined, {
    workspace: { isTrusted: true, textDocuments: [], workspaceFolders: [folder],
      getConfiguration: () => ({ inspect: () => ({ globalValue: cli }) }) },
    Uri: { joinPath: (u, n) => local(path.join(u.fsPath, n)) },
    window: {
      showOpenDialog: () => { dialogs.push('folder'); return [local(path.join(root, 'packages/capped'))]; },
      showInputBox: () => { dialogs.push('input'); return dialogs.length === 2 ? '0.3.0' : 'checkout(0..121)'; },
      showWarningMessage: (title, opts) => {
        assert.ok(opts.modal && title.includes('checkout(0..121)'));
        dialogs.push('decline');
      },
      withProgress: assert.fail,
      showSaveDialog: assert.fail
    }
  });
  const out = path.join(root, 'unapproved');
  await handlers.get('qwain.reviewDependency')({ version: '0.2.0', source: 'packages/higher', answer: 'Fee 5', out }, true);
  assert.deepEqual(messages, []);
  assert.deepEqual(dialogs, ['folder', 'input', 'input', 'decline']);
  assert.ok(!fs.existsSync(out));
});

// Exercise the real manifest and CLI with in-memory editor tabs. Never write
// the unsaved scratch file or the changed module into the example directory.
async function leagueWhy(t, { scratch = false, changedOnOpen = false, cancelFirst = false, broken = false, nested = false } = {}) {
  const { pathToFileURL, fileURLToPath } = require('node:url');
  const dir = path.resolve(__dirname, '../../../examples/league');
  const file = fsPath => ({ scheme: 'file', fsPath, toString: () => pathToFileURL(fsPath).href });
  const folder = { uri: file(dir) };
  const cup = { uri: file(path.join(dir, 'cup')) };
  const document = (uri, text = fs.readFileSync(uri.fsPath, 'utf8')) => ({
    uri, languageId: 'qwain', version: 1, getText: () => text, lineCount: text.split('\n').length,
    lineAt: n => ({ range: { start: { line: n } } })
  });
  const doc = scratch ? document(file(path.join(dir, 'scratch.qw')), boundary) : document(file(path.join(dir, 'main.qw')));
  const docs = [doc], replies = [], visits = [], diffs = [];
  if (broken || nested) {
    const rules = file(path.join(dir, 'cup/rules.qw'));
    const source = fs.readFileSync(rules.fsPath, 'utf8');
    docs.push(document(rules, nested ? source.replace('= 70', '= 75') : source.replace('>= passing', '> passing')));
  }
  let receive, closed = false, dispose;
  const providers = new Map();
  const panel = {
    webview: { onDidReceiveMessage: fn => { receive = fn; }, postMessage: reply => replies.push(reply) },
    onDidDispose: fn => { dispose = fn; }, dispose() { closed = true; dispose(); }
  };
  const host = extensionHost(t, doc, {
    Uri: {
      joinPath: (uri, name) => file(path.join(uri.fsPath, name)),
      parse: uri => uri.startsWith('file:') ? file(fileURLToPath(uri)) : new URL(uri)
    },
    ViewColumn: { One: 1, Beside: 2 },
    workspace: {
      isTrusted: true, workspaceFolders: nested ? [folder, cup] : [folder], textDocuments: docs,
      getWorkspaceFolder: uri => nested && path.dirname(uri.fsPath) === cup.uri.fsPath ? cup : folder,
      getConfiguration: () => ({ inspect: () => ({ globalValue: cli }) }),
      registerTextDocumentContentProvider: (scheme, p) => providers.set(scheme, p),
      async openTextDocument(uri) {
        const text = fs.readFileSync(uri.fsPath, 'utf8');
        const target = document(uri, changedOnOpen ? '# new version\n' + text : text);
        docs.push(target);
        host.opened(target);
        return target;
      }
    },
    window: { createWebviewPanel: () => panel, showTextDocument: (doc, opts) => visits.push({ doc, opts }),
      withProgress: (_, run) => run({}, { onCancellationRequested(stop) {
        if (cancelFirst) { cancelFirst = false; queueMicrotask(stop); }
        return { dispose() {} };
      }}),
      setStatusBarMessage() {} },
    commands: { executeCommand(id, ...args) {
      if (id === 'vscode.diff') return diffs.push(providers.get(args[1].protocol.slice(0,-1)).provideTextDocumentContent(args[1]));
      return host.handlers.get(id)(...args);
    } }
  });
  await host.handlers.get('qwain.why')(doc.uri, doc.version, scratch ? 4 : 7);
  assert.deepEqual(host.messages, []);
  function edit(target) {
    const text = target.getText();
    target.getText = () => text + '\n# changed';
    target.version++;
    host.changed({ document: target, contentChanges: [{}] });
  }
  return { doc, rules: docs[1], html: panel.webview.html, receive, replies, visits, diffs, edit, messages: host.messages, closed: () => closed };
}

test('a nested workspace folder supplies unsaved imports and invalidates the parent recording', { skip: !cli }, async t => {
  const view = await leagueWhy(t, { nested: true });
  assert.match(view.html, /data-index="-1"/);
  assert.match(view.html, /75/);
  view.edit(view.rules);
  assert.equal(view.closed(), true);
});

test('Why previews a single-file fix outside the manifest and rejects it after an edit', { skip: !cli }, async t => {
  const view = await leagueWhy(t, { scratch: true });
  assert.match(view.html, /data-index="-1"/);
  await view.receive(-1);
  assert.deepEqual(view.diffs, [boundary.replace('> 50', '>= 50')]);
  assert.equal(view.doc.getText(), boundary);
  view.edit(view.doc);
  await view.receive(-1);
  assert.equal(view.diffs.length, 1);
});

test('canceling a project repair from Why opens no diff and a fresh request can still succeed', { skip: !cli }, async t => {
  const view = await leagueWhy(t, { broken: true, cancelFirst: true });
  assert.match(view.html, /data-index="-1"/);
  await view.receive(-1);
  assert.deepEqual(view.messages, []);
  assert.deepEqual(view.diffs, []);
  await view.receive(-1);
  assert.deepEqual(view.messages, []);
  assert.deepEqual(view.diffs, [fs.readFileSync(path.resolve(__dirname, '../../../examples/league/cup/rules.qw'), 'utf8')]);
});

test('Why keeps a matching module open and retires the recording when its text changes', { skip: !cli }, async t => {
  for (const changedOnOpen of [false, true]) {
    const view = await leagueWhy(t, { changedOnOpen });
    const target = /data-index="(\d+)" title="Go to source">cup\.rules L9/.exec(view.html);
    const page = { page: { side: 0, tab: 'Trace', focus: 2 } };
    await view.receive(Number(target[1]));
    assert.equal(view.closed(), changedOnOpen);
    if (changedOnOpen) assert.equal(view.visits.length, 0);
    else {
      const [{ doc, opts }] = view.visits;
      assert.equal(path.basename(doc.uri.fsPath), 'rules.qw');
      assert.equal(opts.selection.start.line, 8);
      await view.receive(page);
      assert.equal(view.replies.length, 1);
      view.edit(doc);
    }
    assert.equal(view.closed(), true);
    await view.receive(page);
    assert.equal(view.replies.length, changedOnOpen ? 0 : 1);
  }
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
  const { html } = why.render({ function: 'f', status: 'failed', actual: 2, inputs: ['</h1><img src=x>'],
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

test('runtime hovers skip user methods, comments and strings', () => {
  for (const [word, expected] of [['save', /--allow-save PATH/], ['read_text', /preserving line endings/], ['read_bytes', /--allow-read PATH/], ['create_bytes', /--out/], ['save_bytes', /--allow-save PATH/]]) {
    const text = 'return runtime.files.' + word + '("state.json")';
    assert.match(core.typeAt({ functions: [] }, 1, text, text.indexOf(word), word), expected);
    const other = text.replace('runtime', 'storage');
    assert.equal(core.typeAt({ functions: [] }, 1, other, other.indexOf(word), word), undefined);
  }
  for (const prefix of ['# ', '"', 'store.', 'my_']) {
    const text = prefix + 'runtime.files.create("sum.txt", "42")';
    assert.equal(core.typeAt({ functions: [] }, 1, text, text.indexOf('create'), 'create'), undefined);
  }
});

test('list edits keep earlier rows and expose the checked copy in Why', { skip: !cli }, async () => {
  const source = fs.readFileSync(path.resolve(__dirname, '../../../examples/list-values.qw'), 'utf8');
  const index = await core.request(cli, source, 'inspect');
  assert.equal(index.fullyTyped, true);
  const result = await core.request(cli, source, 'test');
  assert.deepEqual(result.failures, []);
  assert.equal(result.passed.length, 8);
  const snapshot = await core.request(cli, source, 'views', 'repeated([1, 2])');
  assert.deepEqual(snapshot.actual, [[1, 8], [1, 2], [1, 2]]);
  const { html } = why.render(snapshot);
  assert.match(html, /result = <b>\[\[1, 8\], \[1, 2\], \[1, 2\]\]/);
  const edit = await core.request(cli, source, 'compare', ['update(1)', 'update(2)']);
  assert.deepEqual(edit.left.actual, [[1, 2], [7, 4]]);
  assert.deepEqual(edit.right.actual, [[1, 2], [3, 4]]);
  assert.equal(edit.decision.left.action, 'edit');
  assert.equal(edit.decision.left.name, 'row');
  assert.equal(edit.decision.left.value, true);
  assert.equal(edit.decision.right.value, false);
  const updates = edit.left.steps.filter(step => step.action === 'update');
  assert.deepEqual(updates.map(step => step.name), ['row', 'm']);
  assert.ok(updates.every(step => step.control.includes(edit.decision.left.id)));
  assert.match(why.render(edit).html, /edit found/);
  await assert.rejects(core.request(cli, source.replace('var a = xs', 'let a = xs'), 'inspect'),
    error => core.diagnostic(error.message).code === 'edit.immutable' && /Use var/.test(core.commandError(error.message)));
});

test('a dictionary conflict points to both writes, including the unvisited branch', { skip: !cli }, async () => {
  const source = 'fn tea(iced: bool) -> int:\n\tvar prices = {}\n\tif iced:\n\t\tprices["tea"] = 95\n' +
    '\telse:\n\t\tprices["tea"] = "90"\n\treturn prices["tea"]';
  await assert.rejects(core.request(cli, source, 'inspect'), error => {
    const problem = core.diagnostic(error.message);
    assert.equal(problem.line, 6);
    assert.equal(problem.code, 'type.dict_conflict');
    assert.match(problem.message, /prices receives str here and int on line 4/);
    return true;
  });
  assert.match(core.explainError('typed.dict_annotation'), /Dict\[str, int\]/);
  assert.match(core.explainError('type.dict_key d expected str got int'), /keys must be strings/);
});

test('a rejected example points back to its contract and preserves the exact result', { skip: !cli }, async () => {
  const source = 'fn restore(n: int) -> int where (result >= 0, result <= 8):\n' +
    '\texamples:\n\t\t4 => 4\n\t\t9007199254740993 => 8\n\treturn n';
  await assert.rejects(core.request(cli, source, 'test'), e => {
    const problem = core.diagnostic(e.message, e.example, 5);
    assert.equal(problem.line, 4);
    assert.equal(problem.code, 'contract.failed');
    assert.equal(problem.message, 'restore · Result 9007199254740993 violates where condition 2.');
    assert.deepEqual(core.relatedLocations(problem, null, 5), [{ line: 0, message: 'Contract checked here' }]);
    return true;
  });
  const invalid = source.replace('n: int', 'n: int in 0..=32');
  await assert.rejects(core.request(cli, invalid, 'test', 4), e => {
    const problem = core.diagnostic(e.message, e.example, 5);
    assert.equal(problem.line, 4);
    assert.equal(problem.code, 'type.expected');
    assert.equal(problem.message, 'restore · Expected an integer in 0..=32.');
    return true;
  });
});

test('failed examples tolerate older CLIs and never link imported lines to the current file', () => {
  const raw = '17 restore contract.failed restore';
  const old = core.diagnostic(raw);
  assert.equal(old.line, 17);
  assert.equal(old.code, 'contract.failed');
  assert.match(old.message, /where conditions/);
  assert.deepEqual(core.diagnostic(raw, { line: 26 }, 25), old);
  const example = { line: 24, clause: 2, actual: 'false' };
  assert.match(core.diagnostic(raw, example, 25).message, /Result false violates where condition 2/);
  const imported = core.diagnostic('session.rules:3 restore contract.failed cap', example, 25);
  assert.equal(imported.line, 24);
  assert.match(imported.message, /^session.rules:3 · restore · Check the where conditions on cap/);
  assert.deepEqual(core.relatedLocations(imported, null, 25), []);
  for (const actual of ['Hello', 'false\n1', 42, null, '1'.repeat(100)]) {
    assert.equal(core.diagnostic(raw, { ...example, actual }, 25).message, old.message);
  }
});

test('budget errors keep the source line, function and diagnostic code', { skip: !cli }, async () => {
  const source = 'fn repeat(n: int) -> int:\n\texamples:\n\t\t160 => 1\n\tvar text = "x"\n' +
    '\tfor k in 0..19:\n\t\ttext = text + text\n\tfor i in 0..n:\n\t\tlet copy = text\n\treturn 1';
  await assert.rejects(core.request(cli, source, 'test'), error => {
    const problem = core.diagnostic(error.message);
    assert.equal(problem.line, 8);
    assert.equal(problem.code, 'limit.memory');
    assert.match(problem.message, /^repeat · .*cumulative value budget/);
    return true;
  });
  await assert.rejects(core.request(cli, source, 'views', '@3'),
    error => /^L3 · repeat · .*\(limit\.memory\)$/.test(core.commandError(error.message)));
  assert.match(core.commandError('why.incomplete_trace'), /Run the example separately.*why\.incomplete_trace/);
  assert.equal(core.commandError('10 syntax.unknown'), '10 syntax.unknown');
  assert.equal(core.diagnostic('12: Store.update! limit.steps').code, 'limit.steps');
});

test('JSON errors keep the code and identify the enclosing function', { skip: !cli }, async () => {
  const source = 'fn encode(n: int) -> str:\n\texamples:\n\t\t1 => "null"\n' +
    '\tlet value: Option[Option[int]] = Some(None)\n\treturn value.to_json()';
  await assert.rejects(core.request(cli, source, 'test'), error => {
    const problem = core.diagnostic(error.message);
    assert.equal(problem.line, 5);
    assert.equal(problem.code, 'json.ambiguous_null');
    assert.match(problem.message, /^encode · .*Some\(None\).*null/);
    return true;
  });
  assert.equal(core.diagnostic('12: Store.update! json.unsupported_type').code, 'json.unsupported_type');
  assert.match(core.commandError('12 json.ambiguous_null'), /Some\(None\)/);
});

test('imported runtime diagnostics keep the module, line and error code', () => {
  const d = core.diagnostic('codec:3 show json.ambiguous_null');
  assert.equal(d.line, 3);
  assert.equal(d.code, 'json.ambiguous_null');
  assert.equal(d.raw, 'json.ambiguous_null');
  assert.match(d.message, /^codec:3 · show · .*Some\(None\)/);
  assert.match(core.commandError('data.codec:14: Box.emit! json.ambiguous_null'),
    /^data\.codec:14 · Box\.emit! · .*Some\(None\).*\(json\.ambiguous_null\)$/);
  assert.equal(core.diagnostic('codec:3 show limit.memory').code, 'limit.memory');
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
  assert.match(why.render(graph).html, /50 &gt; 50/);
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
  assert.match(why.render(pair, app.project.modules).html, /Go to source">cup.rules L/);
  assert.ok(trace.steps.some(s => s.module === 'cup.rules'));
  assert.match(why.render(trace, app.project.modules).html, /Go to source">cup.rules L/);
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

test('a missed restore and a directory-only move both refresh dependency diagnostics', { skip: !cli }, async t => {
  const { root, run, read } = require('./postage.cjs')(t, false);
  const { pathToFileURL } = require('node:url');
  const file = fsPath => ({ scheme: 'file', fsPath, toString: () => pathToFileURL(fsPath).href });
  const folder = { uri: file(root) };
  const text = read('main.qw');
  const doc = { uri: file(path.join(root, 'main.qw')), languageId: 'qwain', version: 1, getText: () => text,
    lineCount: text.split('\n').length, lineAt: n => ({ text: text.split('\n')[n], firstNonWhitespaceCharacterIndex: 0 }) };
  const watchers = new Map(), reports = [];
  let latest;
  extensionHost(t, doc, {
    Uri: { joinPath: (uri, name) => file(path.join(uri.fsPath, name)) },
    Range: class {}, DiagnosticSeverity: { Error: 0 },
    Diagnostic: class { constructor(_, message) { this.message = message; } },
    diagnostics: {
      delete() { latest = undefined; },
      set(_, rows) { latest = rows.map(r => r.message).join('\n'); reports.push(latest); }
    },
    workspace: {
      isTrusted: true, workspaceFolders: [folder], getWorkspaceFolder: () => folder,
      getConfiguration: () => ({ inspect: () => ({ globalValue: cli }) }),
      createFileSystemWatcher(pattern) {
        const events = {};
        watchers.set(pattern, events);
        return { onDidCreate(fn) { events.add = fn; }, onDidDelete(fn) { events.remove = fn; }, onDidChange() {} };
      }
    }
  });
  async function waitFor(match) {
    for (let i = 0; i < 250; i++) {
      if (latest !== undefined && match.test(latest)) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    assert.fail('Expected ' + match + ' after ' + JSON.stringify(reports));
  }
  await waitFor(/^deps\.missing /);
  assert.ok(!fs.existsSync(path.join(root, 'vendor')));
  run('deps', 'restore'); // No event at all during watcher startup.
  await waitFor(/^$/);
  const lock = read('qwain.lock');
  const tree = watchers.get('**/vendor/**');
  tree.remove(file(path.join(root, 'vendor/other')));
  tree.remove(file(path.join(root, 'examples/vendor/postage')));
  assert.equal(latest, '');
  for (const [dir, events] of [['vendor/postage', tree], ['vendor', watchers.get('**/vendor')]]) {
    const source = path.join(root, dir), held = path.join(root, 'held');
    fs.renameSync(source, held);
    events.remove(file(source));
    await waitFor(/^deps\.missing /);
    assert.equal(fs.existsSync(source), false);
    fs.renameSync(held, source);
    events.add(file(source));
    await waitFor(/^$/);
  }
  assert.equal(read('qwain.lock'), lock);
  assert.equal(read('main.qw'), text);
});

test('pinned modules use verified bytes even with unsaved overlays and late watcher events', { skip: !cli }, async t => {
  const dir = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'qwain-pinned-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const demo = path.resolve(__dirname, '../../../examples/postage');
  for (const name of ['main.qw', 'offer.qw', 'qwain.toml', 'qwain.lock', 'packages']) {
    fs.cpSync(path.join(demo, name), path.join(dir, name), { recursive: true });
  }
  const uriFor = name => require('node:url').pathToFileURL(path.join(dir, name)).href;
  const docs = name => ({ uri: uriFor(name), text: fs.readFileSync(path.join(dir, name), 'utf8') });
  const entry = docs('main.qw');
  const load = (...more) => core.diskProject(dir, 'default', uriFor, [entry, ...more]);
  await assert.rejects(core.inspectProject(cli, load(), entry.uri), /deps\.missing/);
  assert.equal(fs.existsSync(path.join(dir, 'vendor')), false);
  require('node:child_process').execFileSync(cli, ['deps', 'restore'], { cwd: dir, windowsHide: true });
  const name = 'vendor/postage/rates.qw', rates = docs(name);
  const group = load(rates);
  const index = await core.inspectProject(cli, group, rates.uri);
  assert.ok(index.project.pinned.has(name));
  const symbol = core.symbolAt(index, rates.text, { line: 1, character: 9 });
  assert.equal(symbol.canRename, false);
  assert.deepEqual((await group.agentFiles(cli)).map(f => f.path), ['offer.qw']);
  assert.throws(() => require('../src/repair.cjs').resolve({ index }, { path: name }), /pinned/);
  const changed = { ...rates, text: rates.text.replace('50', '60') };
  await assert.rejects(core.inspectProject(cli, load(changed), entry.uri), /deps\.modified/);
  const lock = path.join(dir, 'qwain.lock');
  fs.writeFileSync(lock, fs.readFileSync(lock, 'utf8').replace('0.1.0', '0.1.1'));
  await assert.rejects(group.confirmDisk(cli), e => e.message === core.stale);
  fs.writeFileSync(path.join(dir, name), changed.text);
  await assert.rejects(core.inspectProject(cli, load(rates), entry.uri), /deps\.modified/);
  assert.deepEqual((await group.agentFiles(cli)).map(f => f.path), ['offer.qw']);
});

test('only the answered row reaches the editor, including i64, CRLF and unsaved project inputs', { skip: !cli }, async () => {
  const text = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/freight.qw'), 'utf8').replace(/\r?\n/g, '\r\n');
  const args = ['freight', '(5, 9)', '11'];
  const reply = await core.request(cli, text, 'answer-gap', args);
  assert.equal(reply.status, 'fails');
  assert.equal(reply.actual, '10');
  const edit = gapEdit(text, ...args, reply);
  assert.deepEqual(edit, { line: 8, insert: '\t\t(5, 9) => 11\r\n' });
  for (const bad of [{ line: 1 }, { status: 'passes' }, { function: 'other' },
    { insert: edit.insert + '\t\t(1, 1) => 2\r\n' }, { example: '(9, 5) => 11' }]) {
    assert.throws(() => gapEdit(text, ...args, { ...reply, ...bad }));
  }
  await assert.rejects(core.request(cli, text, 'answer-gap', ['freight', '(5, 9)', '10']), e =>
    e.conflict?.property === 'symmetric(x, y)' && e.conflict.lines.join() === '4,8');
  for (const value of ['3 + 8', '11\nextra', '(11)', 'false']) {
    await assert.rejects(core.request(cli, text, 'answer-gap', ['freight', '(5, 9)', value]));
  }
  const revised = text.replace('\treturn ', edit.insert + '\treturn ');
  const check = await core.request(cli, revised, 'repair', { line: edit.line, explain: {
    target: 'e1', replacement: '11'
  } });
  assert.equal(check.trials[0].regressed, 3);

  const main = { uri: 'file:///demo/main.qw', text:
    'import lib.rate\nfn cost(x: int) -> int:\n    examples:\n        0 => 0\n    return rate(x)' };
  const helper = { uri: 'file:///demo/lib.qw', text: 'pub fn rate(x: int) -> int:\n    return x' };
  const n = '9223372036854775807';
  for (const [body, status] of [['x', 'passes'], ['0', 'fails']]) {
    const group = core.openProject(main.uri, [main, { ...helper, text: helper.text.replace('return x', 'return ' + body) }]);
    const index = await core.inspectProject(cli, group, main.uri);
    const arg = ['cost', n, n];
    const result = await core.projectRun(cli, index, 'answer-gap', arg);
    assert.equal(result.status, status);
    assert.equal(result.actual, body === 'x' ? n : '0');
    assert.equal(gapEdit(main.text, ...arg, result).insert, '        ' + n + ' => ' + n + '\n');
  }
});

test('core diagnostics point to the same invalid operation in a file and an unsaved buffer', { skip: !cli }, async () => {
  for (const [body, code, advice] of [
    ['return n / 2', 'operator.unsupported', '//'],
    ["return n + 'x'", 'type.arithmetic', 'int + str'],
    ['return true -> int', 'type.cast', 'bool -> int'],
    ['let x = "A".bytes() -> str\n\treturn n', 'type.cast', '.to_utf8()'],
    ['let x = "A".bytes().to_json()\n\treturn n', 'json.unsupported_type', '.to_hex()'],
    ['"A".bytes().push!(n)\n\treturn n', 'edit.immutable', 'Bytes.from_list()'],
    ['let bad = n < true\n\treturn n', 'type.comparison', 'int < bool'],
    ['let bad = n in 2\n\treturn n', 'type.membership', 'collection'],
    ['let a, ..middle, b = (n, 2, "x", n)\n\treturn n', 'type.rest_type', 'Tuple field 3 has type str'],
    ['let x = {}.get(n) else return n\n\treturn n', 'type.dict_key', 'keys must be strings'],
    ['return [n]["x"]', 'type.list_index', 'index has type str'],
    ['let x = [n, [false][0]]\n\treturn n', 'type.expected', 'type int'],
    ['let x = [[], [n], [false]]\n\treturn n', 'type.list_item', 'List item 3 has type List[bool]'],
    ['let x = [n][if true: 0 else: 0..1]\n\treturn n', 'type.index_mismatch', 'two ranges'],
    ['let x = if n > 0: [1] else: [false]\n\treturn n', 'type.branch', 'else branch gives List[bool]'],
    ['let a, b = (1, 2, 3)\n\treturn n', 'pattern.arity', 'number of fields'],
    ['let a = (n, "x")[n]\n\treturn n', 'type.tuple_index', 'literal position'],
    ['let x, _ = (n, None)\n\treturn x', 'type.option_annotation', 'Option[int]'],
    ['let x, ..xs = Some([n]) else return\n\treturn x', 'type.pattern_fallback', 'explicit fallback']
  ]) {
    const source = 'fn pairs(n: int) -> int:\n\texamples:\n\t\t4 => 2\n\t' + body + '\n';
    await assert.rejects(core.request(cli, source, 'inspect'), error => {
      const problem = core.diagnostic(error.message);
      assert.equal(problem.line, 4);
      assert.equal(problem.code, code);
      assert.ok(problem.message.includes(advice), problem.message);
      return true;
    });
  }
});

test('loop and match errors point to the header inside a skipped branch', { skip: !cli }, async () => {
  for (const [body, line, code, advice] of [
    ['for a, b in 0..0:\n\t\t\treturn a', 3, 'loop.arity', 'Expected 1 name in for, got 2'],
    ['for k in {}:\n\t\t\treturn n', 3, 'loop.arity', 'key and value'],
    ['let x: int\n\t\t\tmatch n:\n\t\t\t\t0 => 2', 4, 'match.else', 'else arm'],
    ['match true:\n\t\t\ttrue => return n', 3, 'match.missing', 'false'],
    ['let x: int\n\t\t\tif true:\n\t\t\t\t1', 4, 'if.missing_else', 'condition is false']
  ]) {
    const source = 'fn f(n: int) -> int:\n\tif false:\n\t\t' + body + '\n\treturn n\n';
    await assert.rejects(core.request(cli, source, 'inspect'), error => {
      const problem = core.diagnostic(error.message);
      assert.equal(problem.line, line);
      assert.equal(problem.code, code);
      assert.ok(problem.message.includes(advice), problem.message);
      return true;
    });
  }
});

test('collection comparisons distinguish membership, tuple fields and incompatible items', { skip: !cli }, async () => {
  for (const [expression, hint] of [
    ['n == [n]', 'in or not in'],
    ['[n] != n', 'in or not in'],
    ['n == (n, n)', 'same number of fields'],
    ['[n] == [] == [true]', 'List[int] == List[bool]'],
    ['{} == []', 'same collection type']
  ]) {
    const source = 'fn f(n: int) -> bool:\n\treturn ' + expression;
    await assert.rejects(core.request(cli, source, 'inspect'), error => {
      const problem = core.diagnostic(error.message);
      assert.equal(problem.line, 2);
      assert.equal(problem.code, 'type.comparison');
      assert.ok(problem.message.includes(hint), problem.message);
      return true;
    });
  }
});

test('wrapper diagnostics explain the comparison, propagation or missing type', { skip: !cli }, async () => {
  for (const [body, line, code, advice] of [
    ['let b = n == Some(n)', 3, 'type.comparison', 'int == Option[int]'],
    ['let b = Ok(n) == n', 3, 'type.comparison', 'extract the value'],
    ['let x = Err(n) else return', 3, 'type.propagation', 'compatible error type'],
    ['var r = Ok(n)\n\t\tr = Err("late")', 4, 'type.result_annotation', 'var r: Result[int, str]']
  ]) {
    const source = 'fn f(n: int) -> int:\n\tif false:\n\t\t' + body + '\n\treturn n\n';
    await assert.rejects(core.request(cli, source, 'inspect'), error => {
      const problem = core.diagnostic(error.message);
      assert.equal(problem.line, line);
      assert.equal(problem.code, code);
      assert.ok(problem.message.includes(advice), problem.message);
      return true;
    });
  }
});

test('a missing return points to the function even when its example passes', { skip: !cli }, async () => {
  const source = 'fn choose(n: int) -> int:\n\texamples:\n\t\t1 => 1\n\tif n > 0:\n\t\treturn n\n';
  await assert.rejects(core.request(cli, source, 'inspect'), error => {
    const problem = core.diagnostic(error.message);
    assert.equal(problem.line, 1);
    assert.equal(problem.code, 'return.missing');
    assert.match(problem.message, /choose.*fallback return/);
    return true;
  });
});

test('record questions preserve field order and never accept expressions as inputs', { skip: !cli }, async () => {
  const src = 'type Bill:\n\tid: int\n\tflag: bool\nfn keep(p: Bill) -> bool:\n\texamples:\n\t\tBill(7, true) => true\n\treturn p.id == 7\n';
  const report = await core.request(cli, src, 'gaps', 'keep');
  assert.equal(report.questions[0].example, 'Bill(6, true) => ?');
  const input = 'Bill(6, true)';
  const reply = await core.request(cli, src, 'answer-gap', ['keep', input, 'false']);
  assert.equal(gapEdit(src, 'keep', input, 'false', reply).insert, '\t\tBill(6, true) => false\n');
  for (const bad of ['Bill(3+3, true)', 'Bill(f(), true)', 'Bill(6, true)\n', 'Bill(6, true) #']) {
    const example = bad + ' => false';
    assert.throws(() => gapEdit(src, 'keep', bad, 'false', { ...reply, example, insert: '\t\t' + example + '\n' }));
  }
});

test('both bool answers round trip through the editor confirmation frame', { skip: !cli }, async () => {
  const src = 'fn active(n: int) -> bool:\n\texamples:\n\t\t59 => true\n\t\t61 => false\n\treturn n < 60\n';
  const args = { name: 'active', right: src.replace('< 60', '<= 60') };
  const question = await core.request(cli, src, 'distinguish', args);
  assert.equal(question.example, '60 => ?');
  for (const [answer, side] of [['true', 'right'], ['false', 'left']]) {
    const reply = await core.request(cli, src, 'confirm', { ...args, example: question.example, answer });
    assert.equal(reply.selected, side);
    assert.equal(reply.example, '60 => ' + answer);
  }
});
