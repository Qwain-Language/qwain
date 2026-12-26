'use strict';
const vscode = require('vscode');
const core = require('./core.cjs');
const why = require('./why.cjs');
const { workspace, window, languages, commands, Uri, Range } = vscode;
const selector = ['file', 'untitled'].map(scheme => ({ scheme, language: 'qwain' }));
const cli = () => workspace.getConfiguration('qwain').inspect('cliPath')?.globalValue;
const eligible = doc => doc && !doc.isClosed && languages.match(selector, doc) > 0;
const key = doc => doc.uri.toString();

function activate(context) {
  const subs = context.subscriptions;
  const diagnostics = languages.createDiagnosticCollection('qwain');
  const lenses = new vscode.EventEmitter();
  const states = new Map(), previews = new Map();
  const actions = new Set();
  let panel, previewId = 0;
  function clear(doc) {
    const state = states.get(key(doc));
    clearTimeout(state?.timer);
    state?.controller.abort();
    states.delete(key(doc));
    diagnostics.delete(doc.uri);
    for (const action of actions) if (action.doc === doc) action.controller.abort();
    if (panel?.doc === doc) panel.view.dispose();
  }
  subs.push(diagnostics, lenses, { dispose() {
    for (const state of [...states.values()]) clear(state.doc);
    previews.clear();
  }});
  function diagnostic(doc, line, message, raw) {
    const n = Math.min(doc.lineCount - 1, Math.max(0, line - 1));
    const row = doc.lineAt(n);
    const [start, end] = core.fieldRange(raw, row.text) || [row.firstNonWhitespaceCharacterIndex, row.text.length];
    const range = new Range(n, start, n, end);
    const d = new vscode.Diagnostic(range, message, vscode.DiagnosticSeverity.Error);
    d.source = 'Qwain';
    return d;
  }
  function publish(state) {
    if (!state.current() || states.get(key(state.doc)) !== state) return;
    const problems = new Set(state.problems);
    if (state.runProblem) problems.add(state.runProblem);
    const items = [...problems].map(message => {
      const match = /^(\d+):? (.+)$/.exec(message);
      const raw = match?.[2] || message;
      const d = diagnostic(state.doc, Number(match?.[1] || 1), core.explainError(raw), raw);
      if (state.addition && raw.startsWith('call.add_required ')) d.range = asRange(state.addition.range);
      if (d.message !== raw) d.code = raw.split(' ')[0];
      return d;
    });
    for (const [line, failure] of state.results) {
      if (failure) items.push(diagnostic(state.doc, line, why.failure(failure)));
    }
    diagnostics.set(state.doc.uri, items);
    lenses.fire();
  }
  async function inspect(state) {
    if (!state.current()) return;
    try {
      const index = await core.request(cli(), state.source, 'inspect', undefined, state.controller.signal);
      state.addition = core.fieldEdit(state.source, index.fieldFix);
      state.index = index;
      state.problems = index.diagnostics;
    } catch (e) {
      if (state.controller.signal.aborted) return;
      if (e.core || e.message === 'limit.source') {
        state.problems = [e.message];
        if (e.core && e.fieldFix) {
          try { state.addition = core.fieldEdit(state.source, e.fieldFix); } catch { /* diagnostic only */ }
        }
      }
      else state.setupProblem = e.message;
    }
    publish(state);
  }
  function schedule(doc) {
    clear(doc);
    if (!eligible(doc) || !workspace.isTrusted || !core.validPath(cli())) return;
    const state = { ...core.snapshot(doc), controller: new AbortController(), problems: [], results: new Map() };
    states.set(key(doc), state);
    state.timer = setTimeout(() => inspect(state), 320);
    lenses.fire();
  }
  function restart() {
    workspace.textDocuments.filter(eligible).forEach(schedule);
    lenses.fire();
  }
  subs.push(workspace.onDidOpenTextDocument(doc => { if (eligible(doc)) schedule(doc); }),
    workspace.onDidChangeTextDocument(e => { if (eligible(e.document) && e.contentChanges.length) schedule(e.document); }),
    workspace.onDidCloseTextDocument(doc => {
      if (doc.uri.scheme === 'qwain-preview') forget(previews.get(key(doc)));
      else if (states.has(key(doc))) clear(doc);
    }),
    workspace.onDidGrantWorkspaceTrust(restart),
    workspace.onDidChangeConfiguration(e => { if (e.affectsConfiguration('qwain.cliPath')) restart(); }));
  function asRange({ start, end }) {
    return new Range(start.line, start.character, end.line, end.character);
  }
  function symbol(doc, pos) {
    const state = states.get(key(doc));
    if (state?.current() && workspace.isTrusted) return core.symbolAt(state.index, state.source, pos);
  }
  subs.push(languages.registerDefinitionProvider(selector, {
    provideDefinition(doc, pos) {
      const hit = symbol(doc, pos);
      if (hit) return new vscode.Location(doc.uri, asRange(hit.symbol.uses[0].range));
    }
  }), languages.registerReferenceProvider(selector, {
    provideReferences(doc, pos, context) {
      const hit = symbol(doc, pos);
      return hit?.symbol.uses.slice(context.includeDeclaration ? 0 : 1)
        .map(use => new vscode.Location(doc.uri, asRange(use.range))) || [];
    }
  }), languages.registerDocumentSymbolProvider(selector, {
    provideDocumentSymbols(doc) {
      const state = states.get(key(doc));
      if (!state?.current() || !workspace.isTrusted) return [];
      const kinds = { type: vscode.SymbolKind.Struct, function: vscode.SymbolKind.Function };
      return core.symbols(state.index, state.source).map(s => {
        const range = asRange(s.uses[0].range);
        return new vscode.DocumentSymbol(s.name, s.kind, kinds[s.kind] ?? vscode.SymbolKind.Variable, range, range);
      });
    }
  }), languages.registerRenameProvider(selector, {
    prepareRename(doc, pos) {
      const hit = symbol(doc, pos);
      if (hit?.canRename) return asRange(hit.range);
    },
    async provideRenameEdits(doc, pos, name, token) {
      const state = states.get(key(doc)), hit = symbol(doc, pos);
      if (!hit?.canRename || token.isCancellationRequested) return;
      const proposed = await core.rename(cli(), state.source, state.index, hit, name, state.controller.signal);
      assertCurrent(state);
      if (token.isCancellationRequested) return;
      const result = new vscode.WorkspaceEdit();
      for (const edit of proposed) result.replace(doc.uri, asRange(edit.range), edit.newText);
      return result;
    }
  }));
  subs.push(languages.registerCodeActionsProvider(selector, {
    provideCodeActions(doc, range) {
      const state = states.get(key(doc));
      if (!state?.addition || !state.current() || !workspace.isTrusted) return [];
      const { range: target, title } = state.addition;
      if (!range.intersection(asRange(target))) return [];
      const action = new vscode.CodeAction('Preview: ' + title, vscode.CodeActionKind.QuickFix);
      action.command = { command: 'qwain.fix', title, arguments: [doc.uri, doc.version] };
      action.diagnostics = diagnostics.get(doc.uri)?.filter(d => d.code === 'call.add_required');
      return [action];
    }
  }, { providedCodeActionKinds: [vscode.CodeActionKind.QuickFix] }));
  subs.push(languages.registerHoverProvider(selector, {
    provideHover(doc, pos) {
      const state = states.get(key(doc));
      if (!state?.current()) return;
      const index = state.index;
      const origin = core.originAt(index, state.source, doc.offsetAt(pos));
      if (origin) return new vscode.Hover(new vscode.MarkdownString().appendCodeblock(origin.label, 'text'), asRange(origin.range));
      const range = doc.getWordRangeAtPosition(pos);
      if (!range || !index) return;
      const label = core.typeAt(index, pos.line + 1, doc.lineAt(pos.line).text, range.start.character, doc.getText(range));
      if (label) return new vscode.Hover(new vscode.MarkdownString().appendCodeblock(label, 'qwain'), range);
    }
  }));
  subs.push(languages.registerCodeLensProvider(selector, {
    onDidChangeCodeLenses: lenses.event,
    provideCodeLenses(doc) {
      if (!workspace.isTrusted) return [];
      const result = [];
      function add(at, title, command, argument) {
        result.push(new vscode.CodeLens(new Range(at - 1, 0, at - 1, 0), {
          title, command: 'qwain.' + command, arguments: [doc.uri, doc.version, argument]
        }));
      }
      const state = states.get(key(doc));
      if (!core.validPath(cli()) || state?.setupProblem) {
        add(1, 'Select Qwain CLI…', 'selectCli');
        result[0].command.tooltip = state?.setupProblem || core.setup;
        return result;
      }
      if (!state?.index) return [];
      for (const fn of state.index.functions) {
        for (const line of fn.examples) {
          if (!result.length) add(1, '$(run-all) Run all examples', 'test');
          const failed = state.results.get(line);
          add(line, failed ? '$(error) Failed · Run' : state.results.has(line) ? '$(pass) Passed · Run' : '$(play) Run', 'test', line);
          add(line, 'Why?', 'why', line);
          if (failed) add(line, 'Preview fix…', 'fix');
        }
      }
      return result;
    }
  }));

  subs.push(workspace.registerTextDocumentContentProvider('qwain-preview', {
    provideTextDocumentContent(uri) {
      const item = previews.get(uri.toString());
      if (item) return item.left.toString() === uri.toString() ? item.state.source : item.edit.text;
    }
  }));
  function forget(item) {
    if (!item) return;
    previews.delete(item.left.toString());
    previews.delete(item.right.toString());
  }
  async function preview(state, run) {
    if (state.addition) {
      return showDiff(state, state.addition.fix, 'Qwain · ' + state.addition.title + ' · type checked');
    }
    const result = await run('fixes');
    if (!result.fixes.length) {
      return window.showInformationMessage(!result.total ? 'Add an inline example first.' :
        !result.failures ? 'All examples pass.' : 'No edit passed all examples in both interpreters within the search budget.');
    }
    const choices = result.fixes.map(fix => ({ label: `L${fix.line}  ${fix.original} → ${fix.replacement}`, fix }));
    const chosen = choices.length === 1 ? choices[0] : await window.showQuickPick(choices, { title: 'Choose a candidate to preview' });
    if (!chosen) return;
    return showDiff(state, chosen.fix, `Qwain · ${result.total} examples pass in both interpreters`);
  }
  async function showDiff(state, fix, title) {
    assertCurrent(state);
    // Keep a clean source tab alive even if it originally opened in preview mode.
    await window.showTextDocument(state.doc, { preview: false });
    assertCurrent(state);
    const edit = core.change(state.source, fix);
    const id = ++previewId;
    const uri = side => Uri.parse(`qwain-preview:/${id}/${side}.qw`);
    const left = uri('before'), right = uri('proposed');
    const item = { left, right, state, edit, fix };
    previews.set(left.toString(), item);
    previews.set(right.toString(), item);
    try {
      await commands.executeCommand('vscode.diff', left, right, title, { preview: true });
      window.setStatusBarMessage('Qwain · Use the check mark to apply this edit or close the diff to discard it.', 8000);
    } catch (e) {
      forget(item);
      throw e;
    }
  }
  async function finish(uri, apply) {
    const item = previews.get((uri || window.activeTextEditor?.document.uri)?.toString());
    if (!item) throw new Error(core.stale);
    const { state, right, edit, fix } = item;
    const tab = window.tabGroups.all.flatMap(group => group.tabs).find(t =>
      t.input instanceof vscode.TabInputTextDiff && t.input.modified.toString() === right.toString());
    if (!tab) throw new Error(core.stale);
    forget(item);
    await window.tabGroups.close(tab);
    if (!apply) return;
    assertCurrent(state);
    const editor = await window.showTextDocument(state.doc);
    assertCurrent(state);
    const range = new Range(state.doc.positionAt(edit.start), state.doc.positionAt(edit.end));
    if (!await editor.edit(builder => builder.replace(range, fix.replacement))) throw new Error(core.stale);
  }
  async function explain(state, line, run) {
    let report;
    if (!line) {
      const current = window.activeTextEditor;
      const cursor = current?.document === state.doc && current.selection.active.line + 1;
      const index = state.index || await run('inspect');
      const items = index.functions.flatMap(fn => fn.examples.map(n => ({
        label: `${fn.name} · L${n}`, description: state.doc.lineAt(n - 1).text.trim(), line: n
      })));
      if (items.some(item => item.line === cursor)) line = cursor;
      else if (items.length) {
        const picked = await window.showQuickPick([...items, { label: 'Enter a call…' }], { title: 'Which result should Qwain explain?' });
        if (!picked) return;
        line = picked.line;
      }
    }
    if (line) report = await run('why', line);
    else {
      const call = await window.showInputBox({ prompt: 'Enter a pure Qwain call', placeHolder: 'shipping(50)' });
      if (!call) return;
      report = await run('call', call);
    }
    panel?.view.dispose();
    const view = window.createWebviewPanel('qwain.why', 'Why? · ' + report.function,
      vscode.ViewColumn.Beside, { enableScripts: true, localResourceRoots: [] });
    panel = { view, doc: state.doc };
    view.onDidDispose(() => { if (panel?.view === view) panel = undefined; });
    view.webview.onDidReceiveMessage(async i => {
      if (!Number.isSafeInteger(i) || !state.current() || panel?.view !== view) return;
      if (i === -1 && report.status === 'failed') {
        return commands.executeCommand('qwain.fix', state.doc.uri, state.version);
      }
      const step = report.steps[i];
      if (!step || step.module || step.line < 1 || step.line > state.doc.lineCount) return;
      await window.showTextDocument(state.doc, {
        viewColumn: vscode.ViewColumn.One, selection: state.doc.lineAt(step.line - 1).range
      });
    });
    view.webview.html = why.render(report);
  }
  function assertCurrent(state) {
    if (!workspace.isTrusted || !state.current() || states.get(key(state.doc)) !== state) throw new Error(core.stale);
  }
  function register(name, fn) {
    subs.push(commands.registerCommand('qwain.' + name, async (...args) => {
      try {
        if (!workspace.isTrusted) throw new Error('Qwain commands require a trusted workspace.');
        return await fn(...args);
      } catch (e) {
        if (e.name !== 'AbortError') void window.showErrorMessage('Qwain · ' + e.message);
      }
    }));
  }
  register('applyFix', uri => finish(uri, true));
  register('discardFix', uri => finish(uri, false));
  register('selectCli', async () => {
    const picked = await window.showOpenDialog({ title: 'Select a trusted Qwain executable', canSelectMany: false });
    if (!picked) return;
    const file = picked[0].fsPath;
    await core.request(file, 'fn check() -> int:\n\treturn 0\n', 'inspect');
    await workspace.getConfiguration('qwain').update('cliPath', file, vscode.ConfigurationTarget.Global);
  });
  for (const name of ['test', 'why', 'fix']) {
    register(name, async (uri, version, line) => {
      const doc = uri ? workspace.textDocuments.find(d => key(d) === uri.toString()) : window.activeTextEditor?.document;
      if (!eligible(doc)) throw new Error('Open a .qw or .qwain document first.');
      if (!core.validPath(cli())) throw new Error(core.setup);
      const state = states.get(key(doc));
      if (!state || version !== undefined && state.version !== version) throw new Error(core.stale);
      const action = { doc, controller: new AbortController() };
      actions.add(action);
      async function run(mode, arg) {
        assertCurrent(state);
        const result = await core.request(cli(), state.source, mode, arg, action.controller.signal);
        assertCurrent(state);
        return result;
      }
      try {
        if (name === 'fix') return await preview(state, run);
        if (name === 'why') return await explain(state, line, run);
        const report = await run('test', line);
        state.runProblem = undefined;
        if (!line) state.results.clear();
        for (const n of report.passed) state.results.set(n, null);
        for (const row of report.failures) state.results.set(row.line, row);
        publish(state);
        const n = report.passed.length, total = n + report.failures.length;
        window.setStatusBarMessage(total ? `Qwain · ${n}/${total} examples passed` : 'Qwain · No examples', 5000);
      } catch (e) {
        if (name !== 'test' || !e.core) throw e;
        state.runProblem = e.message;
        publish(state);
      } finally { actions.delete(action); }
    });
  }
  restart();
}
module.exports = { activate };
