'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const os = require('node:os');
const fs = require('node:fs');
const http = require('node:http');
const { pathToFileURL } = require('node:url');
const core = require('../src/core.cjs');
const feedback = require('../src/feedback.cjs');
const models = require('../src/models.cjs');
const repair = require('../src/repair.cjs');
const providers = require('../src/providers.cjs');
const ask = require('../src/ask.cjs');
const cli = process.env.QWAIN_BIN;
const examples = path.resolve(__dirname, '../../../examples');
const signal = new AbortController().signal;
const setup = { skip: !cli };
const statement = (replace, target = 'e1') => JSON.stringify({ target, replace });
const stub = (id, text) => ({ id, label: id, send: async () => text });
const taskFor = (choice, report, line) => ({ ...choice, report, line, prompt: models.prompt(choice) });

test('dictionary hints keep local names and diagnostics out of the advice', setup, async () => {
  const source = 'fn tea(n: int) -> int:\n\tvar privatePrices = {}\n\tprivatePrices["hot"] = n\n' +
    '\tprivatePrices["cold"] = 90\n\treturn privatePrices["cold"]';
  for (const [original, replacement, expected] of [
    ['90', 'true', 'Use the same value type as the other writes to this dictionary.'],
    ['"hot"', '1', 'Use a string key for a Qwain dictionary.']
  ]) {
    const edit = { original, replacement, offset: source.indexOf(original), line: original === '90' ? 4 : 3 };
    assert.equal(await feedback.explain(cli, source, edit, signal), expected);
  }
});

async function shipping() {
  const source = fs.readFileSync(path.join(examples, 'shop/boundary.qw'), 'utf8');
  const uri = { scheme: 'untitled', toString: () => 'untitled:shipping.qw' };
  const state = { doc: { uri }, source, index: {}, controller: new AbortController() };
  const run = (mode, arg) => core.request(cli, source, mode, arg);
  const report = await run('repair', { line: 4, sites: true });
  const [site] = await models.targets(state, cli, report, 4, signal);
  return { state, task: taskFor(site, report, 4), run };
}

async function packing(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'qwain-models-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.cpSync(path.join(examples, 'packing'), dir, { recursive: true });
  const uri = p => pathToFileURL(path.join(dir, p)).href;
  const read = p => fs.readFileSync(path.join(dir, p), 'utf8');
  const source = read('order.qw') + '\n# PRIVATE-CALLER-13579\n';
  fs.writeFileSync(path.join(dir, 'order.qw'), source);
  const doc = { uri: uri('order.qw'), text: source };
  const group = core.diskProject(dir, undefined, uri, [doc]);
  const index = await core.inspectProject(cli, group, doc.uri);
  const state = { index, doc, group, source, controller: new AbortController() };
  const run = (mode, arg) => core.projectRun(cli, index, mode, arg);
  const report = await run('repair', { line: 9, sites: true });
  const choices = await models.targets(state, cli, report, 9, signal);
  assert.deepEqual(choices.map(c => c.target), ['packing.qw:e1']);
  return { state, task: taskFor(choices[0], report, 9), run, dir, read };
}

test('only the authorized file reaches each recipient, hidden examples reject overflow locally', setup, async t => {
  const { state, task, run, read, dir } = await packing(t);
  assert.ok(task.prompt.includes(read('packing.qw')));
  assert.doesNotMatch(task.prompt, /order\.qw|PRIVATE-CALLER|quote|9223372036854775807|wrong_result|failure|rate:|=> 12/);
  assert.ok(!task.prompt.includes(dir));
  const seen = [];
  const expressions = [
    'if count == 0: 0 else: (count - 1) // capacity + 1',
    'if count in 0..capacity: count else: (count - 1) // capacity + 1',
    'if count in 3..capacity: count else: if count == 0: 0 else: (count - 1) // capacity + 1',
    'if count == 0: 0 else: (count + capacity - 1) // capacity'
  ];
  const choices = expressions.map((expr, id) => ({ id, label: String(id), async send(message) {
    seen.push(message);
    return statement(expr, 'packing.qw:e1');
  } }));
  const rows = await models.collect(state, task, choices, signal);
  assert.deepEqual(seen, Array(4).fill(task.prompt));
  const result = await models.check(state, 9, rows, run, signal);
  assert.equal(result.checked.length, 3);
  assert.match(result.rejected[0], /overflow/);
  const narrow = (group, answer) => repair.narrow(state, group, answer, (_, mode, arg) => run(mode, arg));
  const first = await narrow(repair.group(state, result.checked, 'quote'));
  assert.equal(first.example, '(2, 7) => ?');
  const second = await narrow(first, '4');
  assert.equal(second.example, '(6, 7) => ?');
  const final = await narrow(second, '4');
  assert.equal(final.total, 15);
  assert.equal(final.fix.replacement, expressions[0]);
  assert.deepEqual(final.origin, { number: 1, label: '0' });
  assert.match(final.edit.caller.text, /\(2, 7\) => 4\n\t\t\(6, 7\) => 4/);
  assert.equal(seen.length, 4);
  assert.equal(read('order.qw'), state.source);
  assert.equal(read('packing.qw'), task.source);
});

test('revocation, unsaved allowed code and standalone mode cannot broaden the export', setup, async t => {
  const { state, task, dir, read } = await packing(t);
  const member = [...state.index.project.members.values()].find(m => m.path === 'packing.qw');
  member.text += '\n# dirty';
  await assert.rejects(models.refresh(state, cli, task, signal), /Save/);
  member.text = task.source;
  const manifest = path.join(dir,'qwain.toml');
  fs.writeFileSync(manifest, read('qwain.toml').split('[agent]')[0]);
  await assert.rejects(models.refresh(state, cli, task, signal), /agent.read/);
  const single = await shipping();
  single.state.doc.uri = { scheme: 'file', fsPath: path.join(dir, 'ignored.qw') };
  fs.writeFileSync(single.state.doc.uri.fsPath, single.state.source);
  await assert.rejects(models.refresh(single.state, cli, single.task, signal), /qwain.toml/);
  delete state.index.project.agentFiles;
  await assert.rejects(models.refresh(state, cli, task, signal), /qwain.toml/);
});

test('concurrent requests keep order, discard repeats and isolate invalid, stalled or failed providers', setup, async () => {
  const { state, task } = await shipping();
  let release;
  const stalled = new Promise(resolve => { release = resolve; });
  const choices = [
    { id: 'a', send: () => stalled },
    { id: 'b', send() { release(statement('total >= 50')); return statement('total >= 50'); } },
    stub('c', statement('total >= 49', 'e3')),
    { id: 'd', send() { throw new Error('private service error'); } },
    { id: 'e', send: () => new Promise(() => {}) },
    stub('f', statement('total >= 48'))
  ];
  const rows = await models.collect(state, task, choices, signal, 50);
  assert.deepEqual(rows.map(r => r.status ?? r.fix.replacement),
    ['total >= 50','Same as #1','Invalid proposal','Request failed','Timed out','total >= 48']);
  assert.ok(!JSON.stringify(rows).includes('private service'));
  await assert.rejects(models.collect(state, task, [...choices, choices[0]], signal), /distinct/);
  await assert.rejects(models.collect(state, task, Array(9).fill(choices[0]), signal), /eight/);
});

test('unchecked model text never gets to supply file names, offsets, extra keys or extra lines', setup, async () => {
  const { state, task } = await shipping();
  const bad = ['{"target":"e3","target":"e1","replace":"true"}',
    '{"target":"e1","replace":"true","offset":0}', statement('total > 50'), statement('true\nreturn 1'),
    statement('x'.repeat(4097)), statement('true\u202e'), statement('true', '../other.qw:e1'),
    'x'.repeat(33000)];
  const rows = await models.collect(state, task, bad.map((s,i) => stub(i,s)), signal);
  assert.ok(rows.every(r => !r.fix && r.status === 'Invalid proposal'));
  await assert.rejects(models.refresh(state, cli, { ...task, prompt: task.prompt + ' more' }, signal), /changed/);
  assert.throws(() => models.prompt({ ...task, source: task.source + '\u202e' }), /preview/);
});

test('cancellation stops every outstanding response, including a provider ignoring its token', setup, async () => {
  const { state, task } = await shipping();
  const controller = new AbortController();
  const calls = [];
  const promises = [0,1,2].map(id => ({ id, send(_, signal) {
    calls.push(signal);
    return new Promise(() => {});
  } }));
  const result = models.collect(state, task, promises, controller.signal);
  controller.abort();
  await assert.rejects(result, { name: 'AbortError' });
  assert.equal(calls.length, 3);
  assert.ok(calls.every(s => s.aborted));
});

test('Ollama transport pins the installed model, rejects remote names and never follows a redirect', async t => {
  for (const value of ['https://localhost', '1.1.1.1', 'user@localhost', '127.0.0.1:0','127.0.0.1/other']) {
    assert.equal(providers.endpoint(value), undefined);
  }
  const model = { name:'local:1', digest:'a'.repeat(64) };
  const messages = [];
  let redirect = false;
  const server = http.createServer(async (req,res) => {
    if (req.url === '/api/tags') return res.end(JSON.stringify({ models:
      [model,{ ...model, remote_host:'remote' },{ ...model, name:'other:cloud' }] }));
    let data = '';
    for await (const chunk of req) data += chunk;
    messages.push([req.url, JSON.parse(data)]);
    if (redirect) return res.writeHead(307,{ location:'/other' }).end();
    res.end(JSON.stringify({ done:true, message:{ role:'assistant', content:statement('x') } }));
  });
  await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
  t.after(() => server.close());
  const list = await providers.ollamaModels('127.0.0.1:' + server.address().port, signal);
  assert.equal(list.length,1);
  assert.equal(await list[0].send('reviewed', signal), statement('x'));
  assert.equal(messages[0][0],'/api/chat');
  assert.deepEqual(messages[0][1].messages,[{ role:'user', content:'reviewed' }]);
  assert.equal(messages[0][1].tools,undefined);
  redirect = true;
  await assert.rejects(list[0].send('second', signal));
  model.digest = 'b'.repeat(64);
  await assert.rejects(list[0].send('third', signal), /changed/);
  assert.equal(messages.length,2);
});

// Drive the actual request and reply commands with scripted UI choices.
// No account, external service, or secret is needed for editor tests.
function editor() {
  const views = new Map(), commands = {}, seen = [], tested = [];
  const controls = { consent: false, execute: false, seen, tested, commands };
  const vscode = {
    Uri: { parse(text) { return { scheme:text.split(':')[0], toString: () => text }; } },
    workspace: {
      registerTextDocumentContentProvider(scheme, provider) { views.set(scheme,provider); },
      onDidCloseTextDocument(close) { controls.close = close; },
      async openTextDocument(uri) {
        const content = views.get(uri.scheme).provideTextDocumentContent(uri);
        return { uri, getText: () => content };
      }
    },
    window: {
      async showTextDocument(document) { this.activeTextEditor = { document }; controls.doc = document; },
      setStatusBarMessage() {},
      async showWarningMessage(_, options, action) {
        if (options?.modal) (controls.confirmations ??= []).push(options.detail);
        if (options?.modal && controls.consent) return action;
      },
      async showQuickPick(choices) {
        if (choices.some(c => c.retry)) {
          controls.retries = choices;
          return choices[controls.retry ?? 0];
        }
        if (choices[0].choice) return choices[0];
        if (choices[0].model) return choices;
        if (choices[0].row) return controls.execute ? choices.slice(0,3) : [];
        return choices.filter(c => !!c.address === !!controls.local);
      }
    },
    LanguageModelChatMessage: { User: content => ({ role:'user', content }) },
    CancellationTokenSource: class { token = {}; cancel() { this.token.canceled = true; } dispose() {} },
    lm: { async selectChatModels() {
      return (controls.models || [50,49,48,47]).map(n => ({
        vendor:'test', id:'model-' + n,
        async sendRequest(messages, options, token) {
          seen.push({ messages, options, token, n });
          const value = controls.reply?.(n) ?? statement('total >= ' + n);
          return { text: [value.slice(0,6), value.slice(6)] };
        }
      }));
    } }
  };
  const start = ask.install(vscode, {
    subs:[], register: (name, fn) => { commands[name] = fn; }, cli: () => cli, actions: new Set(),
    sameEditor({state, binary}) { assert.equal(binary, cli); assert.ok(!state.controller.signal.aborted); },
    progress: (_, title, fn) => fn(),
    async present(_, __, checked) {
      if (controls.dismiss) return false;
      tested.push(...checked);
    }
  });
  return { start, controls };
}

test('editor sends the visible message once per model, and runs only the proposals selected afterwards', setup, async () => {
  const { state, run, task } = await shipping();
  const { start, controls } = editor();
  const { commands, seen, tested } = controls;
  await start(state,4,run,signal);
  assert.equal(controls.doc.getText(), task.prompt);
  assert.equal(seen.length,0);
  await commands.sendModels();
  assert.equal(seen.length,0);
  controls.consent = true;
  await commands.sendModels();
  assert.equal(controls.doc.uri.scheme,'qwain-replies');
  assert.match(controls.doc.getText(), /total >= 47/);
  assert.equal(seen.length,4);
  for (const {messages, options, token} of seen) {
    assert.deepEqual(messages,[{role:'user',content:task.prompt}]);
    assert.deepEqual(options,{});
    assert.ok(token.canceled);
  }
  await assert.rejects(commands.sendModels(), /changed/);
  await commands.checkModels();
  assert.equal(tested.length,0);
  controls.execute = true;
  controls.dismiss = true;
  await commands.checkModels();
  assert.equal(tested.length, 0);
  // Dismissing the function picker must not require another execution.
  controls.execute = false;
  controls.dismiss = false;
  await commands.checkModels();
  assert.deepEqual(tested.map(c => c.fix.replacement), ['total >= 50','total >= 49','total >= 48']);
  await assert.rejects(commands.checkModels(), /changed/);
  assert.equal(seen.length,4);
});

test('a late change to agent.read cancels the send even after consent', setup, async t => {
  const { state, run, dir, read } = await packing(t);
  const { start, controls } = editor();
  await start(state,9,run,signal);
  assert.doesNotMatch(controls.doc.getText(), /PRIVATE-CALLER/);
  controls.consent = true;
  fs.writeFileSync(path.join(dir, 'qwain.toml'), read('qwain.toml').split('[agent]')[0]);
  await assert.rejects(controls.commands.sendModels(), /agent.read/);
  assert.equal(controls.seen.length,0);
});

const badBoxes = 'if count == 0: 0 else: (count + capacity - 1) // capacity';
const goodBoxes = 'if count == 0: 0 else: (count - 1) // capacity + 1';
const boxes = expr => statement(expr, 'packing.qw:e1');

test('only an independently reproduced failure may shape the retry message', setup, async t => {
  const { state, task, run } = await packing(t);
  const rows = await models.collect(state, task, [
    stub('overflow', boxes(badBoxes)),
    stub('private', boxes('if count == 8: 1 else: ' + goodBoxes))
  ], signal);
  const result = await models.check(state, 9, rows, run, signal);
  assert.equal(result.failed.length, 2);
  const again = await models.retryTask(cli, task, rows[0], signal);
  assert.match(again.prompt, /Generated input boxes\(9223372036854775807, 5\).*overflow/);
  assert.doesNotMatch(again.prompt, /order\.qw|PRIVATE-CALLER|quote|rate:|4611686018427387904|runtime\.overflow/);
  const fake = { ...task, report: { failure: { actual: 'DO-NOT-SEND' } } };
  assert.equal((await models.retryTask(cli, fake, rows[0], signal)).prompt, again.prompt);
  assert.equal(await models.retryTask(cli, task, rows[1], signal), undefined);
  await models.refresh(state, cli, again, signal);
  await assert.rejects(models.refresh(state, cli, { ...again, prompt: again.prompt + '!' }, signal), /changed/);
  await assert.rejects(models.retryTask(cli, task, rows[0], AbortSignal.abort()), { name: 'AbortError' });
});

test('retry stays with the original recipient, keeps passing fixes and requires both approvals again', setup, async t => {
  const { state, run, read } = await packing(t);
  const { start, controls: ui } = editor();
  ui.models = [1, 2];
  ui.reply = n => boxes(n === 1 ? 'if count in 0..capacity: count else: (count - 1) // capacity + 1' : badBoxes);
  ui.execute = ui.consent = true;
  ui.retry = 1;
  await start(state, 9, run, signal);
  await ui.commands.sendModels();
  await ui.commands.checkModels();
  assert.equal(ui.doc.uri.scheme, 'qwain-request');
  assert.match(ui.doc.getText(), /Attempt 2 of 3/);
  assert.ok(!ui.doc.getText().includes('count in 0..capacity'));
  assert.equal(ui.tested.length, 0);
  ui.consent = false;
  await ui.commands.sendModels();
  assert.equal(ui.seen.length, 2);
  ui.consent = true;
  ui.models = [999];
  ui.reply = () => boxes(goodBoxes);
  const preview = ui.doc.getText();
  await ui.commands.sendModels();
  assert.deepEqual(ui.seen.map(m => m.n), [1, 2, 2]);
  assert.match(ui.confirmations.at(-1), /Attempt 2 of 3\n.*model-2/);
  assert.deepEqual(ui.seen[2].messages, [{ role: 'user', content: preview }]);
  assert.ok(ui.doc.getText().includes('Attempt 2/3'));
  ui.execute = false;
  await ui.commands.checkModels();
  assert.equal(ui.tested.length, 0);
  ui.execute = true;
  await ui.commands.checkModels();
  assert.deepEqual(ui.tested.map(c => c.origin.number), [1, 2]);
  assert.equal(ui.tested[1].report.total, 13);
  assert.equal(read('order.qw'), state.source);
  assert.ok(read('packing.qw').includes('return count // capacity'));
});

test('a withdrawn permission invalidates a prepared retry before send', setup, async t => {
  const { state, run, dir, read } = await packing(t);
  const { start, controls: ui } = editor();
  ui.models = [1];
  ui.reply = () => boxes(badBoxes);
  ui.execute = ui.consent = true;
  ui.retry = 1;
  await start(state, 9, run, signal);
  await ui.commands.sendModels();
  await ui.commands.checkModels();
  assert.match(ui.doc.getText(), /Attempt 2/);
  fs.writeFileSync(path.join(dir, 'qwain.toml'), read('qwain.toml').split('[agent]')[0]);
  await assert.rejects(ui.commands.sendModels(), /agent.read/);
  assert.equal(ui.seen.length, 1);
});

test('unchanged, malformed and failing answers share one three-attempt limit', setup, async () => {
  const { state, run } = await shipping();
  const { start, controls: ui } = editor();
  ui.models = [1];
  const answers = [statement('total > 50'), 'private-provider-error', statement('total > 60')];
  ui.reply = () => answers.shift();
  ui.consent = true;
  ui.retry = 1;
  await start(state, 4, run, signal);
  await ui.commands.sendModels();
  await ui.commands.checkModels();
  assert.match(ui.doc.getText(), /original expression unchanged/);
  await ui.commands.sendModels();
  await ui.commands.checkModels();
  assert.match(ui.doc.getText(), /Attempt 3 of 3.*\nInvalid response/);
  assert.doesNotMatch(ui.doc.getText(), /private-provider-error/);
  await ui.commands.sendModels();
  ui.execute = true;
  await ui.commands.checkModels();
  await assert.rejects(ui.commands.sendModels(), /changed/);
  assert.equal(ui.seen.length, 3);
  assert.equal(ui.tested.length, 0);
});

test('a syntax retry uses a fixed hint for the rejected expression and keeps the original site', setup, async () => {
  const source = 'fn count(x: int) -> int:\n\texamples:\n\t\t2 => 1\n\treturn x\n';
  const state = { doc: { uri: { scheme: 'untitled' } }, source, index: {} };
  const report = await core.request(cli, source, 'repair', { line: 3, sites: true });
  const [site] = await models.targets(state, cli, report, 3, signal);
  const task = taskFor(site, report, 3);
  for (const [expr, hint] of [
    ['if x < 1: 0 elif x < 3: 1 else: secret', /else: if b:/],
    ['1 if x > 0 else secret', /"value if test else other" to "if test: value else: other"/],
    ['x * 2 if x < 3 else x', /condition first\. Change/],
    ['if x > 0: 1 else if x < 0: 2 else: 3', /condition first\. Write/],
    ['"if" if x > 0 else secret', /Check Qwain syntax/],
    ['if x > 0 and x < 3 or x == 5: 1 else: secret', /parentheses/],
    ['if x < 0: "elif" elif x == 2: 1 else: secret', /Check Qwain syntax/]
  ]) {
    const [row] = await models.collect(state, task, [stub('source', statement(expr))], signal);
    const next = await models.retryTask(cli, task, row, signal);
    assert.match(next.retry.hint, hint);
    assert.doesNotMatch(next.retry.hint, /secret|syntax\.expected|syntax\.trailing/);
    assert.equal(next.target, task.target);
    assert.equal(next.retry.expression, expr);
    await models.refresh(state, cli, next, signal);
  }
});

test('public feedback uses short checked diagnostics, never the text of a compiler error', setup, async () => {
  const { state, task } = await shipping();
  for (const [expr, hint] of [['total > 60', /line 4 still fails\. Expected 0, got 5/],
    ['total === 1', /did not parse/], ['missing > 3', /types and names/],
    ['total + (total > 0) > 50', /numeric types/], ['total < true', /same type/],
    ['total in 3', /collection or range/], ['missing(total) > 0', /Unknown function/]]) {
    const [row] = await models.collect(state, task, [stub('source', statement(expr))], signal);
    const next = await models.retryTask(cli, task, row, signal);
    assert.match(next.retry.hint, hint);
    assert.doesNotMatch(next.retry.hint, /missing|name\.unknown/);
  }
});

test('revoking the export while Ollama confirms the installed model prevents the chat POST', setup, async t => {
  const { state, run, dir, read } = await packing(t);
  const { start, controls: ui } = editor();
  const calls = [];
  const server = http.createServer((req, res) => {
    calls.push(req.url);
    if (calls.length === 2) {
      fs.writeFileSync(path.join(dir, 'qwain.toml'), read('qwain.toml').split('[agent]')[0]);
    }
    res.end(JSON.stringify({ models: [{ name: 'local:1', digest: 'c'.repeat(64) }] }));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const previous = process.env.OLLAMA_HOST;
  t.after(() => {
    server.close();
    if (previous === undefined) delete process.env.OLLAMA_HOST;
    else process.env.OLLAMA_HOST = previous;
  });
  process.env.OLLAMA_HOST = '127.0.0.1:' + server.address().port;
  ui.local = ui.consent = true;
  await start(state, 9, run, signal);
  await assert.rejects(ui.commands.sendModels(), /agent.read/);
  assert.deepEqual(calls, ['/api/tags', '/api/tags']);
  assert.equal(ui.seen.length, 0);
});

test('return to passing fixes without sending another message or rerunning a declined reply', setup, async () => {
  for (const stage of ['request', 'reply', 'third']) {
    const { state, run } = await shipping();
    const { start, controls: ui } = editor();
    ui.models = [50, 60];
    ui.execute = ui.consent = true;
    ui.retry = 1;
    await start(state, 4, run, signal);
    await assert.rejects(ui.commands.reviewPassing(), /changed/);
    await ui.commands.sendModels();
    await ui.commands.checkModels();
    assert.match(ui.doc.getText(), /Attempt 2/);
    if (stage === 'request') {
      ui.consent = false;
      await ui.commands.sendModels();
    } else {
      await ui.commands.sendModels();
      assert.match(ui.doc.getText(), /Passed earlier/);
      if (stage === 'third') {
        await ui.commands.checkModels();
        assert.match(ui.doc.getText(), /Attempt 3/);
      }
    }
    await ui.commands.reviewPassing();
    assert.deepEqual(ui.tested.map(c => c.fix.replacement), ['total >= 50']);
    assert.equal(ui.seen.length, stage === 'request' ? 2 : 3);
    await assert.rejects(ui.commands.reviewPassing(), /changed/);
  }
});

test('editing the source or closing a retry cancels the follow-up before the provider runs', setup, async () => {
  for (const change of ['source', 'close']) {
    const { state, run } = await shipping();
    const { start, controls: ui } = editor();
    ui.models = [60];
    ui.execute = ui.consent = true;
    ui.retry = 1;
    await start(state, 4, run, signal);
    await ui.commands.sendModels();
    await ui.commands.checkModels();
    if (change === 'source') state.controller.abort();
    else ui.close(ui.doc);
    await assert.rejects(ui.commands.sendModels(), /changed/);
    assert.equal(ui.seen.length, 1);
    assert.equal(ui.tested.length, 0);
  }
});

test('reopening a dismissed retry picker preserves the passed result without another execution', setup, async () => {
  const { state, run } = await shipping();
  const { start, controls: ui } = editor();
  ui.models = [50, 60];
  ui.execute = ui.consent = true;
  ui.retry = -1;
  await start(state, 4, run, signal);
  await ui.commands.sendModels();
  await ui.commands.checkModels();
  assert.equal(ui.tested.length, 0);
  ui.execute = false;
  ui.retry = 0;
  await ui.commands.checkModels();
  assert.deepEqual(ui.tested.map(c => c.fix.replacement), ['total >= 50']);
  assert.equal(ui.seen.length, 2);
});

async function localExample(source, line) {
  const uri = { scheme: 'untitled', toString: () => 'untitled:case.qw' };
  const state = { doc: { uri }, source, index: {}, controller: new AbortController() };
  const run = (mode, arg) => core.request(cli, source, mode, arg);
  const report = await run('repair', { line, sites: true });
  const [choice] = await models.targets(state, cli, report, line, signal);
  return { state, task: taskFor(choice, report, line), run };
}

const vote = '## Оценки\r\nfn vote(x: int, y: int) -> int:\r\n\texamples:\r\n' +
  '\t\t(2, 8) => 0\r\n\t\t(7, 3) => 1\r\n\t\t(6, 6) => 0\r\n\t\t(9, 1) => 0\r\n' +
  '\treturn if x >= 7 or y >= 7: 1 else: 0\r\n';
const symmetric = 'if (x >= 7 and y >= 3) or (y >= 7 and x >= 3): 1 else: 0';

test('review both the supplied return and its expression before checking a model edit', setup, async () => {
  const { state, run, task } = await localExample(vote, 4);
  const { start, controls } = editor();
  controls.models = [1, 2];
  controls.consent = true;
  controls.reply = n => statement(n === 1 ? 'return ' + symmetric : symmetric);
  await start(state, 4, run, signal);
  await controls.commands.sendModels();
  assert.equal(controls.tested.length, 0);
  assert.ok(controls.doc.getText().includes('Model returned "return ' + symmetric + '"'));
  assert.ok(controls.doc.getText().includes('Removed the extra return keyword.\n    ' + symmetric));
  assert.match(controls.doc.getText(), /Same as #1/);
  controls.execute = true;
  await controls.commands.checkModels();
  assert.equal(controls.tested.length, 1);
  const { fix, report } = controls.tested[0];
  assert.equal(fix.replacement, symmetric);
  assert.equal(report.total, 4);
  assert.equal(repair.resolve(state, fix).text, vote.replace(task.site.original, symmetric));
  assert.match(repair.traceHint(fix), /\(3, 7\) => \?/);
  assert.equal(state.source, vote);
});

test('return normalization never changes manual input, a predicate, nested targets or extra statements', setup, async () => {
  const { state, task, run } = await localExample(vote, 4);
  const raw = 'return ' + symmetric;
  assert.equal(repair.proposal(state, [task.site], statement(raw)).replacement, raw);
  const bad = ['return', 'return return 1', 'return 1\nreturn 0', 'return 1 # hide',
    'return 1; return 2', 'return \u202e1', 'return 1\r', 'return ' + task.site.original];
  const rows = await models.collect(state, task, bad.map((s, i) => stub(i, statement(s))), signal);
  assert.ok(rows.every(r => !r.fix && r.status === models.invalid));
  assert.equal(rows.at(-1).unchanged, true);
  const branch = await shipping();
  const answer = [stub('a', statement('return true'))];
  for (const [s,t] of [[branch.state, branch.task], [state, { ...task, site: { ...task.site, parent: 'e0' } }]]) {
    const [row] = await models.collect(s, t, answer, signal);
    assert.equal(row.status, models.invalid);
  }
  const [wrong] = await models.collect(state, task, answer, signal);
  const result = await models.check(state, 4, [wrong], run, signal);
  assert.equal(result.checked.length, 0);
  assert.equal(result.failed.length, 1);
});

test('one isolated trial reports a fixed example and a regression without copying private diagnostics', setup, async () => {
  const source = 'fn direction(x: int) -> int:\n\texamples:\n\t\t-4 => -1\n\t\t0 => 0\n\t\t9 => 1\n' +
    '\treturn if x < 0: -1 else: 1\n';
  const { state, task } = await localExample(source, 4);
  const expr = 'if x == 0: 0 else: 1';
  const [row] = await models.collect(state, task, [stub('retry', statement(expr))], signal);
  const fake = { ...task, report: { failure: { actual: 'DO-NOT-SEND' }, trials: ['PRIVATE'] } };
  const again = await models.retryTask(cli, fake, row, signal);
  assert.match(again.prompt, /1 fixed, 1 regressed, 0 still failing/);
  assert.match(again.prompt, /line 4 now passes\. Expected 0, got 0 \(was 1\)\. Inputs \[0\]/);
  assert.match(again.prompt, /line 3 now fails\. Expected -1, got 1 \(was -1\)\. Inputs \[-4\]/);
  assert.doesNotMatch(again.prompt, /DO-NOT-SEND|PRIVATE|before_events/);
  await models.refresh(state, cli, { ...again, report: task.report }, signal);
});

test('a remaining public failure is distinct from a new regression', setup, async () => {
  const { state, task } = await localExample(vote, 4);
  const expr = 'if x >= 7: 1 else: 0';
  const [row] = await models.collect(state, task, [stub('vote', statement(expr))], signal);
  const retry = await models.retryTask(cli, task, row, signal);
  assert.match(retry.retry.hint, /1 fixed, 0 regressed, 1 still failing/);
  assert.match(retry.retry.hint, /line 7 still fails\. Expected 0, got 1 \(was 1\)\. Inputs \[9,1\]/);
  const original = 'fn label(x: int) -> str:\n\texamples:\n\t\t1 => "right"\n\treturn "before"\n';
  const strings = await localExample(original, 3);
  const [wrong] = await models.collect(strings.state, strings.task, [stub('l', statement('"after"'))], signal);
  const next = await models.retryTask(cli, strings.task, wrong, signal);
  assert.match(next.retry.hint, /line 3 still fails/);
  assert.doesNotMatch(next.retry.hint, /before|after|right/);
});
