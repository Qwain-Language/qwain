'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { review, request, answerError } = require('../src/dependency.cjs');
const core = require('../src/core.cjs');
const cli = process.env.QWAIN_BIN;
const project = require('./postage.cjs');
const spec = { name: 'postage', version: '0.3.0', source: 'packages/capped', entry: 'default', query: 'checkout(0..121)' };
const local = fsPath => ({ fsPath, scheme: 'file', toString: () => pathToFileURL(fsPath).href });

// Only dialogs are simulated. The extension, CLI and files use the paired build.
function editor(root, options = {}) {
  const folder = { uri: local(root) };
  const doc = file => ({ isDirty: true, uri: local(path.join(root, file)) });
  const workspace = { isTrusted: true, workspaceFolders: [folder], textDocuments: [] };
  const seen = [], messages = [], copied = [], opened = [];
  const at = (stage, value) => {
    seen.push(stage);
    options.on?.(stage, workspace);
    return options.cancel === stage ? undefined : value;
  };
  const api = {
    workspace,
    Uri: { joinPath: (uri, name) => local(path.join(uri.fsPath, name)) },
    env: { clipboard: { writeText: value => copied.push(value) } },
    window: {
      showOpenDialog: () => at('folder', [local(path.join(root, options.source ?? spec.source))]),
      showInputBox: ({ title, prompt, validateInput }) => {
        if (title.startsWith('Proposed version')) {
          assert.ok(validateInput('1_x'));
          return at('version', spec.version);
        }
        if (title.startsWith('Which call')) {
          assert.ok(validateInput('checkout(0..)'));
          assert.ok(validateInput('checkout(0..2) --out file'));
          return at('range', options.query ?? spec.query);
        }
        assert.equal(title, options.title ?? 'checkout(100) => ?');
        assert.doesNotMatch(prompt, /Fee |installed|candidate/i);
        const answer = options.answer ?? 'Fee 5';
        assert.equal(validateInput(answer), undefined);
        return at('answer', answer);
      },
      showWarningMessage: (title, opts, action) => {
        assert.ok(opts.modal);
        assert.match(opts.detail, /0\.1\.0 → 0\.3\.0/);
        assert.match(opts.detail, /vendor\/postage\/rates\.qw/);
        assert.match(opts.detail, /trust both sources/);
        return at('approve', action);
      },
      showInformationMessage: (text, opts, action) => {
        messages.push(text, opts?.detail ?? '');
        if (opts === 'Copy Example') return at('copy', opts);
        if (opts === 'Open Example') return at('open', opts);
        if (action) {
          assert.ok(opts.modal && opts.detail.includes('private'));
          return at('save', action);
        }
      },
      showSaveDialog: () => at('destination', local(path.join(root, options.out ?? 'review'))),
      showTextDocument: uri => opened.push(path.relative(root, uri.fsPath).split(path.sep).join('/'))
    }
  };
  const settings = { cli, entry: 'default' };
  const hooks = { cli: () => settings.cli, entry: () => settings.entry, progress: (controller, label, call) => {
    seen.push('run');
    assert.ok(controller.signal && label);
    return call();
  } };
  return { invoke: () => review(api, folder, hooks), workspace, settings, seen, messages, copied, opened, doc };
}

test('the answer is one typed UTF-8 value, including exact i64 limits and empty text', () => {
  for (const s of ['-9223372036854775808', '9223372036854775807', '+0', '0000000000000000000001']) {
    assert.equal(answerError('int', s), undefined);
  }
  for (const s of ['-9223372036854775809', '9223372036854775808', '0x42', '1 + 1', '']) assert.ok(answerError('int', s));
  assert.equal(answerError('bool', 'false'), undefined);
  assert.ok(answerError('bool', 'False'));
  for (const s of ['', ' ', '🦊'.repeat(1024), '{total}\t\\"']) assert.equal(answerError('str', s), undefined);
  for (const s of ['\x00', '\ud800', '\r', 'Fee 5\n', 'я'.repeat(2049)]) assert.ok(answerError('str', s));
});

test('one question, two separate reviews or a requirement for a third version', { skip: !cli }, async t => {
  const { root, run, read } = project(t);
  const old = [read('main.qw'), read('qwain.lock'), run('project', '--agent')];
  for (const [fee, selected, version] of [[0, 'installed', '0.1.0'], [5, 'candidate', '0.3.0'], [3, null, null]]) {
    const out = 'review ' + fee;
    const ui = editor(root, { answer: 'Fee ' + fee, out });
    await ui.invoke();
    const prefix = ['folder', 'version', 'range', 'approve', 'run', 'answer', 'run'];
    if (selected) {
      assert.deepEqual(ui.seen, [...prefix, 'save', 'destination', 'open']);
      assert.deepEqual(ui.opened, [out + '/main.qw']);
      assert.ok(ui.messages[0].includes(selected));
      assert.ok(read(out + '/qwain.lock').includes(version));
      assert.ok(read(out + '/main.qw').includes('100 => "Fee ' + fee + '"'));
      assert.match(run('test', out, '--typed'), /5\/5 examples/);
      assert.equal(run('project', out, '--agent'), old[2]);
    } else {
      assert.deepEqual(ui.seen, [...prefix, 'copy']);
      assert.match(ui.messages[0], /4\/5 .*4\/5/);
      assert.deepEqual(ui.copied, ['100 => "Fee 3"']);
      assert.ok(!fs.existsSync(path.join(root, out)));
    }
    assert.deepEqual([read('main.qw'), read('qwain.lock'), run('project', '--agent')], old);
  }
});

test('cancel at any dialog, including the final destination', { skip: !cli }, async t => {
  const { root } = project(t);
  for (const cancel of ['folder', 'version', 'range', 'approve', 'answer', 'save', 'destination']) {
    const ui = editor(root, { cancel });
    await ui.invoke();
    assert.equal(ui.seen.at(-1), cancel);
    assert.deepEqual(ui.copied, []);
    if (!ui.seen.includes('answer')) assert.ok(!ui.seen.includes('run'));
    assert.ok(!fs.existsSync(path.join(root, 'review')));
  }
});

test('no running or restoring from an untrusted, incomplete or dirty workspace', { skip: !cli }, async t => {
  const { root, run } = project(t, false);
  const ui = editor(root);
  ui.workspace.isTrusted = false;
  await assert.rejects(ui.invoke(), { message: core.setup });
  ui.workspace.isTrusted = true;
  await assert.rejects(ui.invoke(), /restore/);
  assert.ok(!fs.existsSync(path.join(root, 'vendor')));
  run('deps', 'restore');
  for (const name of ['qwain.toml', 'qwain.lock', 'main.qw', 'offer.qw', 'vendor/postage/price.qwain', 'packages/capped/rates.qw']) {
    ui.workspace.textDocuments = [ui.doc(name)];
    await assert.rejects(ui.invoke(), /Save or discard/);
  }
  assert.ok(!ui.seen.includes('run'));
  await assert.rejects(editor(root, { source: '../outside' }).invoke(), /inside the project/);
});

test('invalidate a cached plan or answer after a file, trust or selection change', { skip: !cli }, async t => {
  const { root } = project(t);
  for (const when of ['approve', 'answer', 'destination']) {
    const ui = editor(root, { on(stage) {
      if (stage === when) fs.appendFileSync(path.join(root, 'packages/capped/rates.qw'), '\n# revised\n');
    } });
    await assert.rejects(ui.invoke(), /stale_revision/);
  }
  for (const change of ['entry', 'cli', 'folder', 'trust', 'buffer']) {
    const ui = editor(root, { on(stage, workspace) {
      if (stage !== 'answer') return;
      if (change === 'entry') ui.settings.entry = 'history';
      if (change === 'cli') ui.settings.cli = '';
      if (change === 'folder') workspace.workspaceFolders = [];
      if (change === 'trust') workspace.isTrusted = false;
      if (change === 'buffer') workspace.textDocuments.push(ui.doc('offer.qw'));
    } });
    await assert.rejects(ui.invoke(), change === 'buffer' ? /Save or discard/ : { message: core.stale });
    assert.equal(ui.seen.at(-1), 'answer');
  }
  assert.ok(!fs.existsSync(path.join(root, 'review')));
});

test('agreement, budget exhaustion and a failed baseline have different outcomes', { skip: !cli }, async t => {
  const { root } = project(t);
  const ui = editor(root, { query: 'checkout(0..100)' });
  ui.workspace.textDocuments.push(ui.doc('notes.txt'));
  await ui.invoke();
  assert.match(ui.messages[0], /100 pairs.*Other inputs/);
  assert.ok(!ui.seen.includes('answer'));
  await assert.rejects(editor(root, { query: 'checkout(-300..100)' }).invoke(), /256.*smaller range.*limit\.probe.*checkout\(-44\.\.=99\)/);
  await assert.rejects(editor(root, { source: 'packages/higher' }).invoke(), /examples passed/);
  const bad = editor(root, { query: 'main(0..1)' });
  await assert.rejects(bad.invoke(), /pure function.*probe\.pure_function/);
  assert.ok(!bad.seen.includes('approve'));
});

test('the ticket, call and generated example preserve the last signed integer', { skip: !cli }, async t => {
  const { root } = project(t);
  const n = '9223372036854775807';
  const s = { ...spec, query: 'checkout(' + n + '..=' + n + ')' };
  const { probe: plan } = await request(cli, root, s);
  const { probe: { question } } = await request(cli, root, s, { revision: plan.revision });
  assert.equal(question.input.$integer, n);
  assert.equal(question.call, 'checkout(' + n + ')');
  const reply = await request(cli, root, s, { question, answer: 'Fee 0' });
  assert.equal(reply.probe.decision.example, n + ' => "Fee 0"');
  await assert.rejects(request(cli, root, s, { question, answer: 'Fee 5\n' }), { message: core.stale });
  await assert.rejects(request(cli, root, s, { question: { ...question, path: '../main.qw' }, answer: 'Fee 5' }));
  await assert.rejects(request(cli, root, s, { revision: 'invalid' }));
});
