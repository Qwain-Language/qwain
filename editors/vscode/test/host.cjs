// Run inside an isolated VS Code extension test host. The profile must be disposable.
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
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
    log('Single and full runs OK');
    await commands.executeCommand('qwain.why', doc.uri, doc.version, 4);
    const tabs = () => window.tabGroups.all.flatMap(g => g.tabs);
    await until(() => tabs().some(t => t.label.includes('Why?')), 'trace');
    log('Why panel OK');
    await commands.executeCommand('qwain.fix', doc.uri, doc.version);
    const diff = await until(() => tabs().find(t => t.input instanceof vscode.TabInputTextDiff), 'diff');
    const proposed = await workspace.openTextDocument(diff.input.modified);
    assert.equal(proposed.getText(), doc.getText().replace('> 50', '>= 50'));
    assert.equal(doc.getText(), input);
    log('Read-only preview OK');
    await commands.executeCommand('qwain.discardFix', diff.input.modified);
    assert.equal(doc.getText(), input);
    await commands.executeCommand('qwain.fix', doc.uri, doc.version);
    await commands.executeCommand('qwain.applyFix');
    await until(() => doc.getText() === input.replace('> 50', '>= 50'), 'applied edit');
    assert.ok(doc.isDirty);
    await commands.executeCommand('qwain.test', doc.uri, doc.version);
    await until(() => !failures().length, 'passing tests');
    await commands.executeCommand('undo');
    await until(() => doc.getText() === input, 'single undo');
    log('Discard, apply, rerun and undo OK');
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
    log('PASS');
  } catch (e) {
    log('FAIL ' + e.stack);
    throw e;
  }
};
