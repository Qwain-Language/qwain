// Run inside an isolated VS Code extension test host. The profile must be disposable.
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
const vscode = require('vscode');
const { workspace, commands, window, languages, Position } = vscode;
async function until(get, name) {
  for (let i = 0; i < 100; ++i) {
    const item = await get();
    if (item) return item;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw new Error('Timed out waiting for ' + name);
}
exports.run = async function () {
  const log = line => {
    console.log(line);
    if (process.env.QWAIN_TEST_LOG) fs.appendFileSync(process.env.QWAIN_TEST_LOG, line + '\n');
  };
  try {
    assert.ok(process.env.QWAIN_BIN && process.env.QWAIN_TEST_LOG, 'Use an isolated test profile');
    const config = workspace.getConfiguration('qwain');
    await config.update('cliPath', process.env.QWAIN_BIN, vscode.ConfigurationTarget.Global);
    const input = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/boundary.qw'), 'utf8');
    const doc = await workspace.openTextDocument({ language: 'qwain', content: input });
    const editor = await window.showTextDocument(doc);
    const extension = vscode.extensions.getExtension('qwain-language.qwain');
    await extension.activate();
    log('Activated in VS Code ' + vscode.version);
    {
      const source = 'fn restore(n: int) -> int where (result >= 0, result <= 8):\n' +
        '\texamples:\n\t\t4 => 4\n\t\t9 => 8\n\treturn n';
      const sample = await workspace.openTextDocument({ language: 'qwain', content: source });
      await window.showTextDocument(sample);
      const problems = () => languages.getDiagnostics(sample.uri).filter(d => d.source === 'Qwain');
      const lens = await until(async () => (await commands.executeCommand('vscode.executeCodeLensProvider', sample.uri))?.
        find(b => b.range.start.line === 2 && b.command.command === 'qwain.test'), 'valid example');
      assert.equal(problems().length, 0);
      await commands.executeCommand('qwain.test');
      const failure = await until(() => problems().find(d => d.code === 'contract.failed'), 'contract example');
      assert.equal(failure.range.start.line, 3);
      assert.match(failure.message, /Result 9 violates where condition 2/);
      assert.equal(failure.relatedInformation[0].location.range.start.line, 0);
      await commands.executeCommand(lens.command.command, ...lens.command.arguments);
      assert.equal(problems().length, 1);
      const edit = new vscode.WorkspaceEdit();
      edit.replace(sample.uri, sample.lineAt(4).range, '\treturn if n > 8: 8 else: n');
      assert.ok(await workspace.applyEdit(edit));
      await until(() => problems().length === 0, 'retire stale contract error');
      await commands.executeCommand('qwain.test');
      assert.equal(problems().length, 0);
      await window.showTextDocument(doc);
      log('Rejected result, example location, contract link and invalidation OK');
    }
    {
      const core = require(path.join(extension.extensionPath, 'src/core.cjs'));
      const { findGaps } = require(path.join(extension.extensionPath, 'src/gaps.cjs'));
      const file = fs.readFileSync(path.resolve(__dirname, '../../../examples/shop/freight.qw'), 'utf8');
      const target = await workspace.openTextDocument({ language: 'qwain', content: file });
      await window.showTextDocument(target);
      const state = core.snapshot(target);
      const cli = () => process.env.QWAIN_BIN;
      const run = (mode, arg) => core.request(cli(), state.source, mode, arg);
      state.index = await run('inspect');
      const dialogs = {
        showQuickPick: async choices => choices[0],
        showInputBox: async opts => {
          assert.equal(opts.title, 'freight · (5, 9) => ?');
          return '11';
        },
        showInformationMessage: async (label, opts, action) => {
          assert.ok(opts.modal && opts.detail.includes('returns 10'));
          assert.equal(action, 'Add Example');
          return action;
        },
        showTextDocument: (...args) => window.showTextDocument(...args),
        setStatusBarMessage() {}
      };
      await findGaps({ window: dialogs }, state, { run, cli, assertCurrent: () => assert.ok(state.current()) });
      const eol = state.source.includes('\r\n') ? '\r\n' : '\n';
      assert.equal(target.getText(), state.source.replace('\treturn ', '\t\t(5, 9) => 11' + eol + '\treturn '));
      assert.ok(target.isDirty);
      await commands.executeCommand('undo');
      await until(() => target.getText() === state.source, 'undo answered example');
      await window.showTextDocument(doc);
      log('One confirmed example inserted in the unsaved buffer and undone OK');
    }
    const lenses = () => commands.executeCommand('vscode.executeCodeLensProvider', doc.uri);
    const buttons = await until(async () => {
      const results = await lenses();
      return results?.length >= 7 && results;
    }, 'example buttons');
    const hovers = await commands.executeCommand('vscode.executeHoverProvider', doc.uri, new Position(6, 5));
    assert.match(hovers.flatMap(h => h.contents.map(c => c.value)).join('\n'), /total: int/);
    log('Example buttons and hover OK');
    const selected = buttons.find(b => b.range.start.line === 3 && b.command.command === 'qwain.test');
    await commands.executeCommand(selected.command.command, ...selected.command.arguments);
    const failures = () => languages.getDiagnostics(doc.uri).filter(d => d.source === 'Qwain');
    await until(() => failures().some(d => d.range.start.line === 3 && /Expected 0, got 5/.test(d.message)), 'failed example');
    await commands.executeCommand('qwain.test');
    assert.equal(failures().length, 1);
    const fix = await until(async () => (await lenses()).find(b => b.command.command === 'qwain.fix'), 'failed lens');
    assert.equal(fix.command.arguments[2], 4);
    log('Single and full runs OK');
    assert.ok((await lenses()).some(l => l.command.command === 'qwain.askModels' && l.command.arguments[2] === 4));
    const modelSource = 'fn plus(n: int) -> int:\n\texamples:\n\t\t4 => 5\n\treturn n - 1\n';
    const modelDoc = await workspace.openTextDocument({ language: 'qwain', content: modelSource });
    await window.showTextDocument(modelDoc, { preview: false });
    await commands.executeCommand('qwain.askModels', modelDoc.uri, modelDoc.version, 3);
    const requestDoc = await until(() => window.activeTextEditor?.document.uri.scheme === 'qwain-request' &&
      window.activeTextEditor.document, 'model message');
    assert.ok(requestDoc.getText().includes(modelSource));
    assert.match(requestDoc.getText(), /Failing example on line 3: 4 => 5/);
    assert.ok(!requestDoc.getText().includes('wrong_result'));
    await commands.executeCommand('workbench.action.closeActiveEditor');
    assert.equal(modelDoc.getText(), modelSource);
    await window.showTextDocument(doc, { preview: false });
    log('Read-only model message opened and discarded without sending OK');
    await commands.executeCommand('qwain.why', doc.uri, doc.version, 4);
    const tabs = () => window.tabGroups.all.flatMap(g => g.tabs);
    await until(() => tabs().some(t => t.label.includes('Why?')), 'trace');
    log('Why panel OK');
    await commands.executeCommand('qwain.compare', doc.uri, doc.version, ['@4', 'shipping(51)']);
    await until(() => tabs().some(t => t.label.includes('Why? · Compare · shipping')), 'comparison');
    log('Comparison of an unsaved example and a call OK');
    const explain = (await lenses()).find(b => b.command.command === 'qwain.explainFixes');
    assert.equal(explain.command.arguments[2], 4);
    const explained = commands.executeCommand(explain.command.command, ...explain.command.arguments);
    const diff = await until(async () => {
      const shown = tabs().find(t => t.input instanceof vscode.TabInputTextDiff);
      if (shown) return shown;
      await commands.executeCommand('workbench.action.acceptSelectedQuickOpenItem');
    }, 'checked diff from the first passing explanation');
    await explained;
    const proposed = await workspace.openTextDocument(diff.input.modified);
    assert.equal(proposed.getText(), doc.getText().replace('> 50', '>= 50'));
    assert.equal(doc.getText(), input);
    log('Explain fixes opened a checked, read-only preview OK');
    await commands.executeCommand('qwain.discardFix', diff.input.modified);
    assert.equal(doc.getText(), input);
    await commands.executeCommand('qwain.fix', doc.uri, doc.version);
    assert.deepEqual(await commands.executeCommand('qwain.applyFix'), { passed: 3, total: 3 });
    await until(() => doc.getText() === input.replace('> 50', '>= 50'), 'applied edit');
    assert.ok(doc.isDirty);
    await until(() => !failures().length, 'passing tests');
    await until(async () => (await lenses()).filter(l => l.command.title.includes('Passed')).length === 3, 'checked lenses');
    await commands.executeCommand('undo');
    await until(() => doc.getText() === input, 'single undo');
    log('Discard, apply, rerun and undo OK');
    const diffFor = scheme => tabs().find(t => t.input instanceof vscode.TabInputTextDiff &&
      t.input.modified.scheme === scheme);
    async function compare(doc, line, second) {
      const before = doc.getText();
      await commands.executeCommand('qwain.fix', doc.uri, doc.version, line);
      const first = await until(() => diffFor('qwain-preview'), 'first checked fix');
      assert.match(first.input.modified.path, /\/repair-proposed\.qw$/);
      await commands.executeCommand('qwain.compareFixes', first.input.modified, second);
      const unchecked = await until(() => diffFor('qwain-proposal'), 'second proposal');
      assert.ok(!diffFor('qwain-preview') && !diffFor('qwain-choice'));
      await commands.executeCommand('qwain.checkProposal', unchecked.input.modified);
      const q = await until(() => diffFor('qwain-choice'), 'blind question');
      assert.ok(!diffFor('qwain-preview'));
      assert.equal(doc.getText(), before);
      return q;
    }
    const review = fs.mkdtempSync(path.join(path.dirname(process.env.QWAIN_TEST_LOG), 'review-'));
    const competitor = JSON.stringify({ target: 'e1', replace: 'total >= 49' });
    const shipping = () => compare(doc, 4, competitor);
    const question = await shipping();
    assert.match(question.label, /shipping\(49\) => \?/);
    assert.equal((await workspace.openTextDocument(question.input.original)).getText(), input.replace('> 50', '>= 50'));
    assert.equal((await workspace.openTextDocument(question.input.modified)).getText(), input.replace('> 50', '>= 49'));
    await commands.executeCommand('qwain.applyFix', question.input.modified);
    assert.equal(doc.getText(), input);
    await commands.executeCommand('qwain.answerQuestion', question.input.modified, '9223372036854775808');
    assert.ok(diffFor('qwain-choice'));
    await commands.executeCommand('qwain.answerQuestion', question.input.modified, '5');
    const chosen = await until(() => diffFor('qwain-preview'), 'selected fix and new example');
    const expected = input.replace('> 50', '>= 50').replace('80 => 0', '80 => 0\n\t\t49 => 5');
    assert.equal((await workspace.openTextDocument(chosen.input.modified)).getText(), expected);
    assert.equal(doc.getText(), input);
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', chosen.input.modified), { passed: 4, total: 4 });
    assert.equal(doc.getText(), expected);
    await commands.executeCommand('undo');
    await until(() => doc.getText() === input, 'undo example and expression together');
    fs.writeFileSync(path.join(review, 'boundary.qw'), input);
    const save = (...args) => execFileSync(process.env.QWAIN_BIN, ['repair', 'boundary.qw', '4', ...args],
      { cwd: review, windowsHide: true });
    save('--sites', '--out', 'shipping-sites');
    save('--replace', 'e1', 'total >= 49', '--snapshot', 'shipping-sites', '--out', 'shipping');
    fs.writeFileSync(path.join(review, 'shipping', 'candidate.qw'), 'untrusted text');
    const savedQuestion = await compare(doc, 4, vscode.Uri.file(path.join(review, 'shipping', 'review.json')));
    await commands.executeCommand('qwain.answerQuestion', savedQuestion.input.modified, '0');
    const right = await until(() => diffFor('qwain-preview'), 'second fix from disk');
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', right.input.modified), { passed: 4, total: 4 });
    assert.equal(doc.getText(), input.replace('> 50', '>= 49').replace('80 => 0', '80 => 0\n\t\t49 => 0'));
    await commands.executeCommand('undo');
    await until(() => doc.getText() === input, 'undo saved decision');
    log('Second fix from a saved review ignores candidate.qw OK');
    const reject = await shipping();
    await commands.executeCommand('qwain.answerQuestion', reject.input.modified, '6');
    assert.equal(doc.getText(), input);
    assert.ok(!diffFor('qwain-choice') && !diffFor('qwain-preview'));
    const canceled = await shipping();
    await commands.executeCommand('qwain.discardFix', canceled.input.modified);
    await commands.executeCommand('qwain.answerQuestion', canceled.input.modified, '0');
    assert.ok(!diffFor('qwain-preview'));
    assert.equal(doc.getText(), input);
    log('Blind question, invalid number, confirmed example, one Undo, reject both and discard OK');
    async function addFix(uri, target, replace) {
      await commands.executeCommand('qwain.addFix', uri, JSON.stringify({ target, replace }));
      const proposal = await until(() => diffFor('qwain-proposal'), 'extra unchecked proposal');
      await commands.executeCommand('qwain.checkProposal', proposal.input.modified);
      return until(() => diffFor('qwain-choice'), 'question across fixes');
    }
    const originalPair = await shipping();
    const restored = await addFix(originalPair.input.modified, 'e1', 'total >= 51');
    assert.equal(restored.label, originalPair.label);
    assert.equal(doc.getText(), input);
    const three = await addFix(restored.input.modified, 'e1', 'total >= 48');
    assert.match(three.label, /shipping\(49\) => \? · 3 of 3/);
    assert.match((await workspace.openTextDocument(three.input.modified)).getText(), /Fix 3.*\ntotal >= 48/);
    await commands.executeCommand('qwain.answerQuestion', three.input.modified, '0');
    const next = await until(() => diffFor('qwain-choice'), 'second blind question');
    assert.match(next.label, /shipping\(48\) => \? · 2 of 3/);
    assert.ok(!next.input.modified.path.includes('open-'));
    await commands.executeCommand('qwain.addFix', next.input.modified, JSON.stringify({ target: 'e1', replace: 'total >= 47' }));
    assert.ok(!diffFor('qwain-proposal'));
    await commands.executeCommand('qwain.answerQuestion', next.input.modified, '5');
    const winner = await until(() => diffFor('qwain-preview'), 'unique fix');
    assert.equal(doc.getText(), input);
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', winner.input.modified), { passed: 5, total: 5 });
    assert.equal(doc.getText(), input.replace('> 50', '>= 49').replace('80 => 0', '80 => 0\n\t\t49 => 0\n\t\t48 => 5'));
    await commands.executeCommand('undo');
    await until(() => doc.getText() === input, 'undo both answers and one expression');
    const four = await addFix((await addFix((await shipping()).input.modified, 'e1', 'total >= 48')).input.modified,
      'e1', 'total >= 47');
    assert.match(four.label, /shipping\(48\) => \? · 4 of 4/);
    await commands.executeCommand('qwain.rejectFixes', four.input.modified);
    assert.ok(!diffFor('qwain-choice') && !diffFor('qwain-preview'));
    const equivalent = await addFix((await shipping()).input.modified, 'e1', 'total > 49');
    await commands.executeCommand('qwain.answerQuestion', equivalent.input.modified, '5');
    const tie = await until(() => diffFor('qwain-tie'), 'no winner');
    assert.match(tie.label, /2 of 3 fixes/);
    await commands.executeCommand('qwain.applyFix', tie.input.modified);
    assert.ok(!diffFor('qwain-preview'));
    await commands.executeCommand('qwain.rejectFixes', tie.input.modified);
    assert.equal(doc.getText(), input);
    log('Three fixes, two answers, one Undo, balanced four-way question, reject all and unresolved tie OK');
    const staleQuestion = await shipping();
    const alter = new vscode.WorkspaceEdit();
    alter.insert(doc.uri, new Position(0, 0), '# newer\n');
    assert.ok(await workspace.applyEdit(alter));
    await commands.executeCommand('qwain.answerQuestion', staleQuestion.input.modified, '0');
    assert.equal(doc.getText(), '# newer\n' + input);
    assert.ok(!diffFor('qwain-preview'));
    await commands.executeCommand('qwain.discardFix', staleQuestion.input.modified);
    await window.showTextDocument(doc);
    await commands.executeCommand('undo');
    await until(() => doc.getText() === input, 'undo source change');
    log('Stale question rejected OK');
    const xorSource = fs.readFileSync(path.resolve(__dirname, '../../../examples/why-xor/xor.qw'), 'utf8')
      .replace('b * both + bias', 'b * both - bias');
    const xor = await workspace.openTextDocument({ language: 'qwain', content: xorSource });
    await window.showTextDocument(xor, { preview: false });
    const other = JSON.stringify({ target: 'e6', replace: 'a * either + b * both + bias' });
    const predict = await compare(xor, 23, other);
    assert.match(predict.label, /predict\(1, 1, 0, 1, 1\) => \?/);
    await commands.executeCommand('qwain.answerQuestion', predict.input.modified, '1');
    const selectedXor = await until(() => diffFor('qwain-preview'), 'XOR decision');
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', selectedXor.input.modified), { passed: 9, total: 9 });
    assert.match(xor.getText(), /\(1, 1, 0, 1, 1\) => 1/);
    assert.match(xor.getText(), /b \* both \+ bias/);
    assert.match(xor.getText(), /bias \+ delta/);
    await commands.executeCommand('undo');
    await until(() => xor.getText() === xorSource, 'undo XOR decision');
    log('XOR decision through predict and nine examples OK');
    await window.showTextDocument(doc);
    await commands.executeCommand('qwain.fix', doc.uri, doc.version);
    const stale = await until(() => tabs().find(t => t.input instanceof vscode.TabInputTextDiff), 'old preview');
    const change = new vscode.WorkspaceEdit();
    change.replace(doc.uri, doc.lineAt(6).range, '\tif unknown > 50:');
    await workspace.applyEdit(change);
    await commands.executeCommand('qwain.applyFix', stale.input.modified);
    assert.equal(doc.getText(), input.replace('total > 50', 'unknown > 50'));
    log('Stale edit rejected');
    await until(() => failures().some(d => d.range.start.line === 6 && d.message.includes('unknown')), 'unsaved edit');
    log('Unsaved diagnostic OK');
    await until(() => !tabs().some(t => t.label.includes('Why?')), 'stale trace removal');
    const records = fs.readFileSync(path.resolve(__dirname, '../../../examples/records.qw'), 'utf8');
    const sample = await workspace.openTextDocument({ language: 'qwain', content: records.replace('+score: 0', 'score: 0') });
    await window.showTextDocument(sample);
    const problem = await until(() => languages.getDiagnostics(sample.uri)
      .find(d => d.source === 'Qwain' && d.code === 'call.add_required'), 'field diagnostic');
    assert.equal(sample.getText(problem.range), 'score');
    const available = await commands.executeCommand('vscode.executeCodeActionProvider', sample.uri, problem.range);
    const add = available.find(item => item.command?.command === 'qwain.fix');
    assert.ok(add, 'Qwain field quick fix');
    await commands.executeCommand(add.command.command, ...add.command.arguments);
    const preview = await until(() => tabs().find(t => t.input instanceof vscode.TabInputTextDiff), 'field preview');
    assert.equal((await workspace.openTextDocument(preview.input.modified)).getText(), records);
    assert.equal(sample.getText(problem.range), 'score');
    await commands.executeCommand('qwain.applyFix', preview.input.modified);
    await until(() => sample.getText() === records, 'applied field addition');
    await until(async () => (await commands.executeCommand('vscode.executeCodeLensProvider', sample.uri))?.length &&
      !languages.getDiagnostics(sample.uri).some(d => d.source === 'Qwain'), 'corrected record');
    const origin = await commands.executeCommand('vscode.executeHoverProvider', sample.uri,
      sample.positionAt(records.lastIndexOf('..person')));
    assert.match(origin.flatMap(h => h.contents.map(c => c.value)).join('\n'), /name\s+← person.name[\s\S]+score\s+← 0/);
    log('Field quick fix, preview, apply and origin hover OK');
    const team = sample.positionAt(records.indexOf('+team') + 1);
    const definition = await commands.executeCommand('vscode.executeDefinitionProvider', sample.uri, team);
    assert.ok(definition.some(d => sample.getText(d.range || d.targetSelectionRange) === 'team'));
    const rename = await commands.executeCommand('vscode.executeDocumentRenameProvider', sample.uri, team, 'club');
    assert.deepEqual(rename.get(sample.uri).map(e => e.newText), ['club', 'team: club']);
    assert.equal(sample.getText(), records);
    log('Definition and checked rename preserve the field label OK');
    const agent = await workspace.openTextDocument({ language: 'qwain', content:
      '# ⏱\nfn seconds(minutes: int, extra: int) -> int:\n\texamples:\n\t\t(2, 3) => 123\n\t\t(0, 7) => 7\n\treturn minutes + extra\n' });
    await window.showTextDocument(agent, { preview: false });
    const agentSource = agent.getText();
    fs.writeFileSync(path.join(review, 'clock.qw'), agentSource);
    const verify = (...args) => execFileSync(process.env.QWAIN_BIN, ['repair', 'clock.qw', '4', ...args],
      { cwd: review, windowsHide: true });
    verify('--sites', '--out', 'sites');
    verify('--replace', 'e1', 'minutes * 60 + extra', '--snapshot', 'sites', '--out', 'proposal');
    fs.writeFileSync(path.join(review, 'proposal', 'candidate.qw'), 'untrusted text');
    const proposal = vscode.Uri.file(path.join(review, 'proposal', 'review.json'));
    const sites = vscode.Uri.file(path.join(review, 'sites', 'review.json'));
    async function unchecked(file, text) {
      await commands.executeCommand('qwain.reviewRepair', agent.uri, agent.version, file, text);
      const tab = await until(() => diffFor('qwain-proposal'), 'unchecked proposal');
      assert.equal(agent.getText(), agentSource);
      assert.ok(!diffFor('qwain-preview'));
      return tab.input.modified;
    }
    // The bad expression is visible before a check, yet can never reach Apply.
    const bad = await unchecked(sites, JSON.stringify({ target: 'e1', replace: 'unknown_minutes + extra' }));
    assert.match((await workspace.openTextDocument(bad)).getText(), /unknown_minutes/);
    await commands.executeCommand('qwain.applyFix', bad);
    assert.equal(agent.getText(), agentSource);
    assert.ok(diffFor('qwain-proposal'));
    await commands.executeCommand('qwain.checkProposal', bad);
    assert.ok(!diffFor('qwain-preview'));
    assert.equal(agent.getText(), agentSource);
    const pasted = await unchecked(sites, JSON.stringify({ target: 'e1', replace: 'minutes * 60 + extra' }));
    await commands.executeCommand('qwain.checkProposal', pasted);
    const checked = await until(() => diffFor('qwain-preview'), 'checked proposal');
    await commands.executeCommand('qwain.discardFix', checked.input.modified);
    assert.equal(agent.getText(), agentSource);
    log('Proposed JSON is visible before checking, cannot skip verification, and can be discarded OK');
    const proposedUri = await unchecked(proposal);
    assert.equal((await workspace.openTextDocument(proposedUri)).getText(),
      agentSource.replace('minutes + extra', 'minutes * 60 + extra'));
    await commands.executeCommand('qwain.checkProposal', proposedUri);
    const saved = await until(() => diffFor('qwain-preview'), 'saved repair');
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', saved.input.modified), { passed: 2, total: 2 });
    assert.equal(agent.getText(), agentSource.replace('minutes + extra', 'minutes * 60 + extra'));
    assert.equal(fs.readFileSync(path.join(review, 'clock.qw'), 'utf8'), agentSource);
    await commands.executeCommand('qwain.reviewRepair', agent.uri, agent.version, proposal);
    assert.ok(!tabs().some(t => t.input instanceof vscode.TabInputTextDiff));
    await commands.executeCommand('undo');
    await until(() => agent.getText() === agentSource, 'undo saved repair');
    log('Saved expression replayed, forged candidate ignored, stale review rejected OK');
    const root = fs.mkdtempSync(path.join(path.dirname(process.env.QWAIN_TEST_LOG), 'league-'));
    fs.mkdirSync(path.join(root, 'cup'));
    const [main, round, rules] = await Promise.all(['main.qw', 'cup/round.qwain', 'cup/rules.qw']
      .map(file => {
        fs.copyFileSync(path.resolve(__dirname, '../../../examples/league', file), path.join(root, file));
        return workspace.openTextDocument(path.join(root, file));
      }));
    for (const file of [rules, round, main]) await window.showTextDocument(file, { preview: false });
    await commands.executeCommand('qwain.useProject');
    const current = main.positionAt(main.getText().indexOf('current('));
    const lookup = () => commands.executeCommand('vscode.executeDefinitionProvider', main.uri, current);
    await until(async () => (await lookup()).some(d => (d.uri || d.targetUri).toString() === round.uri.toString()),
      'cross-file definition');
    const refs = await commands.executeCommand('vscode.executeReferenceProvider', rules.uri,
      rules.positionAt(rules.getText().indexOf('qualifies')));
    assert.ok(refs.some(r => r.uri.toString() === round.uri.toString() && r.range.start.line === 7));
    const ruleEditor = await window.showTextDocument(rules, { preview: false });
    const threshold = rules.getText().indexOf('= 70') + 2;
    const before = rules.getText();
    assert.ok(await ruleEditor.edit(b => b.replace(new vscode.Range(
      rules.positionAt(threshold), rules.positionAt(threshold + 2)), '75')));
    await commands.executeCommand('qwain.test', main.uri, main.version);
    await until(() => languages.getDiagnostics(main.uri).some(d =>
      d.range.start.line === 6 && d.message.includes('Try again')), 'unsaved dependency');
    await commands.executeCommand('undo');
    await until(() => rules.getText() === before, 'restored dependency');
    await commands.executeCommand('qwain.test', main.uri, main.version);
    assert.equal(languages.getDiagnostics(main.uri).filter(d => d.source === 'Qwain').length, 0);
    const op = before.indexOf('>= passing');
    assert.ok(await ruleEditor.edit(b => b.delete(new vscode.Range(rules.positionAt(op + 1), rules.positionAt(op + 2)))));
    const wrong = rules.getText();
    await commands.executeCommand('qwain.test', main.uri, main.version, 7);
    const projectFix = await until(async () => (await commands.executeCommand('vscode.executeCodeLensProvider', main.uri))
      .find(b => b.command.command === 'qwain.fix' && b.command.arguments[2] === 7), 'project repair lens');
    await commands.executeCommand(projectFix.command.command, ...projectFix.command.arguments);
    const projectDiff = await until(() => tabs().find(t => t.input instanceof vscode.TabInputTextDiff), 'project repair');
    assert.equal((await workspace.openTextDocument(projectDiff.input.original)).getText(), wrong);
    assert.equal((await workspace.openTextDocument(projectDiff.input.modified)).getText(), before);
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', projectDiff.input.modified), { passed: 7, total: 7 });
    assert.equal(rules.getText(), before);
    assert.equal(fs.readFileSync(rules.fileName, 'utf8'), before);
    await commands.executeCommand('undo');
    await until(() => rules.getText() === wrong, 'undo project fix');
    await commands.executeCommand('undo');
    await until(() => rules.getText() === before, 'restore project');
    log('Unsaved module repaired from its caller, 7 examples rechecked and one undo OK');
    await commands.executeCommand('qwain.closeProject');
    log('Cross-file navigation, unsaved dependency, examples and undo OK');
    const packing = path.join(review, 'packing');
    fs.mkdirSync(packing);
    for (const name of ['order.qw', 'packing.qw', 'qwain.toml']) {
      fs.copyFileSync(path.resolve(__dirname, '../../../examples/packing', name), path.join(packing, name));
    }
    execFileSync(process.env.QWAIN_BIN, ['repair', '.', 'order.qw:9', '--sites', '--out', 'ask'],
      { cwd: packing, windowsHide: true });
    const boxes = await workspace.openTextDocument(path.join(packing, 'packing.qw'));
    const order = await workspace.openTextDocument(path.join(packing, 'order.qw'));
    await window.showTextDocument(boxes, { preview: false });
    await window.showTextDocument(order, { preview: false });
    await commands.executeCommand('qwain.useProject');
    const ask = vscode.Uri.file(path.join(packing, 'ask', 'review.json'));
    const askToCheck = async replace => {
      const answer = JSON.stringify({ target: 'packing.qw:e1', replace });
      await commands.executeCommand('qwain.reviewRepair', order.uri, order.version, ask, answer);
      const tab = await until(() => diffFor('qwain-proposal'), 'proposal in imported file');
      await commands.executeCommand('qwain.checkProposal', tab.input.modified);
    };
    const old = boxes.getText();
    await askToCheck('(count + capacity - 1) // capacity');
    assert.ok(!diffFor('qwain-preview'));
    assert.equal(boxes.getText(), old);
    const answer = 'count // capacity + (1 - (capacity - count % capacity) // capacity)';
    await askToCheck(answer);
    const safe = await until(() => diffFor('qwain-preview'), 'checked import');
    assert.equal((await workspace.openTextDocument(safe.input.modified)).getText(),
      old.replace('count // capacity', answer));
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', safe.input.modified), { passed: 13, total: 13 });
    assert.equal(boxes.getText(), old.replace('count // capacity', answer));
    assert.equal(fs.readFileSync(boxes.fileName, 'utf8'), old);
    assert.ok(!order.isDirty);
    await commands.executeCommand('undo');
    await until(() => boxes.getText() === old, 'undo agent proposal');
    const originalOrder = order.getText();
    const formula = 'if count == 0: 0 else: (count - 1) // capacity + 1';
    const alternative = 'if count in 0..capacity: count else: (count - 1) // capacity + 1';
    execFileSync(process.env.QWAIN_BIN, ['repair', '.', 'order.qw:9', '--replace', 'packing.qw:e1',
      alternative, '--snapshot', 'ask', '--out', 'other'], { cwd: packing, windowsHide: true });
    const otherReview = vscode.Uri.file(path.join(packing, 'other', 'review.json'));
    fs.writeFileSync(path.join(packing, 'other', 'candidate.qw'), 'Not a verified source');
    async function quoteQuestion() {
      await askToCheck(formula);
      const first = await until(() => diffFor('qwain-preview'), 'first checked formula');
      await commands.executeCommand('qwain.compareFixes', first.input.modified, otherReview);
      const second = await until(() => diffFor('qwain-proposal'), 'second unchecked formula');
      assert.equal((await workspace.openTextDocument(second.input.modified)).getText(),
        old.replace('count // capacity', alternative));
      await commands.executeCommand('qwain.checkProposal', second.input.modified);
      const choice = await until(() => diffFor('qwain-choice'), 'question in private caller');
      assert.match(choice.label, /order\.qw · quote\(2, 7\) => \?/);
      assert.equal(order.getText(), originalOrder);
      assert.equal(boxes.getText(), old);
      return choice.input.modified;
    }
    await commands.executeCommand('qwain.answerQuestion', await quoteQuestion(), '6');
    assert.ok(!diffFor('qwain-preview'));
    assert.equal(order.getText(), originalOrder);
    assert.equal(boxes.getText(), old);
    const staleQuote = await quoteQuestion();
    await window.showTextDocument(boxes, { preview: false });
    const newer = new vscode.WorkspaceEdit();
    newer.insert(boxes.uri, new Position(0, 0), '# newer\n');
    assert.ok(await workspace.applyEdit(newer));
    await commands.executeCommand('qwain.answerQuestion', staleQuote, '4');
    assert.ok(!diffFor('qwain-preview'));
    assert.equal(order.getText(), originalOrder);
    assert.equal(boxes.getText(), '# newer\n' + old);
    await commands.executeCommand('qwain.discardFix', staleQuote);
    await window.showTextDocument(boxes);
    await commands.executeCommand('undo');
    await until(() => boxes.getText() === old, 'restore changed formula');
    log('Two project repairs, forged saved source, reject both and stale dependency OK');
    await commands.executeCommand('qwain.answerQuestion', await quoteQuestion(), '4');
    const both = await until(() => diffFor('qwain-preview'), 'checked two-file edit');
    const combined = (await workspace.openTextDocument(both.input.modified)).getText();
    assert.ok(combined.includes('# packing.qw\n') && combined.includes(formula));
    assert.ok(combined.includes('# order.qw\n') && combined.includes('(2, 7) => 4'));
    assert.equal(order.getText(), originalOrder);
    assert.equal(boxes.getText(), old);
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', both.input.modified), { passed: 14, total: 14 });
    assert.equal(boxes.getText(), old.replace('count // capacity', formula));
    assert.equal(order.getText(), originalOrder.replace('\treturn boxes', '\t\t(2, 7) => 4\n\treturn boxes'));
    assert.equal(fs.readFileSync(boxes.fileName, 'utf8'), old);
    assert.equal(fs.readFileSync(order.fileName, 'utf8'), originalOrder);
    log('Project answer and expression changed together, 14 examples and unchanged disk OK');
    await commands.executeCommand('undo');
    await until(() => boxes.getText() === old && order.getText() === originalOrder, 'undo both project edits');
    log('One undo restores the project example and its imported expression OK');
    const groupQuestion = await addFix(await quoteQuestion(), 'packing.qw:e1',
      'if count in 3..capacity: count else: ' + formula);
    assert.match(groupQuestion.label, /order\.qw · quote\(2, 7\) => \? · 3 of 3/);
    await commands.executeCommand('qwain.answerQuestion', groupQuestion.input.modified, '4');
    const finalQuestion = await until(() => diffFor('qwain-choice'), 'second project question');
    assert.match(finalQuestion.label, /quote\(6, 7\) => \? · 2 of 3/);
    await commands.executeCommand('qwain.answerQuestion', finalQuestion.input.modified, '4');
    const projectWinner = await until(() => diffFor('qwain-preview'), 'project winner');
    assert.deepEqual(await commands.executeCommand('qwain.applyFix', projectWinner.input.modified), { passed: 15, total: 15 });
    assert.equal(boxes.getText(), old.replace('count // capacity', formula));
    assert.equal(order.getText(), originalOrder.replace('\treturn boxes', '\t\t(2, 7) => 4\n\t\t(6, 7) => 4\n\treturn boxes'));
    assert.equal(fs.readFileSync(boxes.fileName, 'utf8'), old);
    assert.equal(fs.readFileSync(order.fileName, 'utf8'), originalOrder);
    await commands.executeCommand('undo');
    await until(() => boxes.getText() === old && order.getText() === originalOrder, 'undo project rounds');
    log('Three project repairs, two caller examples, 15 passed and one Undo OK');
    await commands.executeCommand('qwain.closeProject');
    log('Packing proposal checked with private caller cases, rejected overflow, 13 passed and undo OK');
    // The launcher optionally supplies a disposable copy of examples/league.
    const folder = path.join(path.dirname(process.env.QWAIN_TEST_LOG), 'manifest-fixture');
    if (workspace.workspaceFolders?.length && path.relative(workspace.workspaceFolders[0].uri.fsPath, folder) === '') {
      const app = await workspace.openTextDocument(path.join(folder, 'main.qw'));
      await window.showTextDocument(app, { preview: false });
      const modulePath = path.join(folder, 'cup/round.qwain');
      const onCall = app.positionAt(app.getText().indexOf('current('));
      const definitionAt = async line => (await commands.executeCommand(
        'vscode.executeDefinitionProvider', app.uri, onCall)).some(d =>
          path.relative((d.uri || d.targetUri).fsPath, modulePath) === '' &&
          (d.range || d.targetSelectionRange).start.line === line);
      await until(() => definitionAt(3), 'automatic manifest, closed dependency');
      assert.ok(!workspace.textDocuments.some(d => path.relative(d.uri.fsPath, modulePath) === ''));
      const runProject = () => commands.executeCommand('qwain.testProject');
      assert.deepEqual(await runProject(), { passed: 7, total: 7, executed: 7, reused: 0 });
      assert.deepEqual(await runProject(), { passed: 7, total: 7, executed: 0, reused: 7 });
      const original = fs.readFileSync(modulePath, 'utf8');
      fs.writeFileSync(modulePath, '# changed on disk\n' + original);
      await until(() => definitionAt(4), 'closed file changed on disk');
      assert.equal((await runProject()).passed, 7);
      const player = await workspace.openTextDocument(path.join(folder, 'cup/rules.qw'));
      const pane = await window.showTextDocument(player, { preview: false });
      const at = player.getText().indexOf('= 70') + 2;
      assert.ok(await pane.edit(b => b.replace(new vscode.Range(player.positionAt(at),
        player.positionAt(at + 2)), '75')));
      assert.deepEqual(await runProject(), { passed: 4, total: 7, executed: 4, reused: 3 });
      await commands.executeCommand('workbench.action.closeQuickOpen');
      log('Incremental tests on unsaved default change OK');
      await until(() => languages.getDiagnostics(app.uri).some(d =>
        d.message.includes('Try again')), 'manifest overlay on disk');
      await commands.executeCommand('undo');
      await commands.executeCommand('qwain.test', app.uri, app.version);
      assert.equal(languages.getDiagnostics(app.uri).filter(d => d.source === 'Qwain').length, 0);
      log('Automatic folder, unopened import, disk watcher and unsaved module OK');
      // The dependency stays closed until Apply. Only its new buffer should change.
      const broken = original.replace('return qualifies(player)', 'return qualifies(player) == false');
      fs.writeFileSync(modulePath, broken);
      await until(() => definitionAt(3), 'closed file changed again');
      await commands.executeCommand('qwain.fix', app.uri, app.version, 7);
      const closed = await until(() => tabs().find(t => t.input instanceof vscode.TabInputTextDiff), 'closed module diff');
      assert.equal((await workspace.openTextDocument(closed.input.original)).getText(), broken);
      assert.ok(!workspace.textDocuments.some(d => path.relative(d.uri.fsPath, modulePath) === ''));
      assert.deepEqual(await commands.executeCommand('qwain.applyFix', closed.input.modified), { passed: 7, total: 7 });
      assert.equal(fs.readFileSync(modulePath, 'utf8'), broken);
      const changed = window.activeTextEditor.document;
      assert.equal(path.relative(changed.fileName, modulePath), '');
      assert.equal(changed.getText(), broken.replace('== false', '!= false'));
      assert.ok(changed.isDirty);
      await commands.executeCommand('undo');
      await until(() => changed.getText() === broken, 'undo closed module');
      log('Closed import edited only in memory and rechecked with both interpreters OK');
    }
    log('PASS');
  } catch (e) {
    log('FAIL ' + e.stack);
    throw e;
  }
};
