'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const os = require('node:os');
const fs = require('node:fs');
const http = require('node:http');
const { pathToFileURL } = require('node:url');
const core = require('../src/core.cjs');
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
      onDidCloseTextDocument() {},
      async openTextDocument(uri) {
        const content = views.get(uri.scheme).provideTextDocumentContent(uri);
        return { uri, getText: () => content };
      }
    },
    window: {
      async showTextDocument(document) { this.activeTextEditor = { document }; controls.doc = document; },
      setStatusBarMessage() {},
      async showWarningMessage(_, options, action) {
        if (options?.modal && controls.consent) return action;
      },
      async showQuickPick(choices) {
        if (choices[0].choice) return choices[0];
        if (choices[0].model) return choices;
        if (choices[0].row) return controls.execute ? choices.slice(0,3) : [];
        return choices.filter(c => !c.address);
      }
    },
    LanguageModelChatMessage: { User: content => ({ role:'user', content }) },
    CancellationTokenSource: class { token = {}; cancel() { this.token.canceled = true; } dispose() {} },
    lm: { async selectChatModels() {
      return [50,49,48,47].map(n => ({
        vendor:'test', id:'model-' + n,
        async sendRequest(messages, options, token) {
          seen.push({ messages, options, token });
          const value = statement('total >= ' + n);
          return { text: [value.slice(0,6), value.slice(6)] };
        }
      }));
    } }
  };
  const start = ask.install(vscode, {
    subs:[], register: (name, fn) => { commands[name] = fn; }, cli: () => cli, actions: new Set(),
    sameEditor({state, binary}) { assert.equal(binary, cli); assert.ok(!state.controller.signal.aborted); },
    progress: (_, title, fn) => fn(),
    async present(_, __, checked) { tested.push(...checked); }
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
