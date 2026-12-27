'use strict';
const vscode = require('vscode');
const core = require('./core.cjs');
const fs = require('node:fs');
const why = require('./why.cjs');
const { workspace, window, languages, commands, Uri, Range } = vscode;
const selector = ['file', 'untitled'].map(scheme => ({ scheme, language: 'qwain' }));
const cli = () => workspace.getConfiguration('qwain').inspect('cliPath')?.globalValue;
const eligible = doc => doc && !doc.isClosed && languages.match(selector, doc) > 0;
const key = doc => doc.uri.toString();

function activate(context) {
  const subs = context.subscriptions;
  const installed = core.installedPath();
  function canOffer() {
    try { return installed && fs.lstatSync(installed).isFile(); }
    catch { return false; }
  }
  const diagnostics = languages.createDiagnosticCollection('qwain');
  const lenses = new vscode.EventEmitter();
  const states = new Map(), previews = new Map();
  const actions = new Set();
  const folders = new Map(), selections = new Map();
  const manual = core.projectSession();
  subs.push(manual);
  let panel, previewId = 0, entry, group;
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
    group?.controller.abort();
    for (const g of folders.values()) { g.controller.abort(); g.session.dispose(); }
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
      const problem = core.diagnostic(message);
      const d = diagnostic(state.doc, problem.line, problem.message, problem.raw);
      if (state.addition && problem.code === 'call.add_required') d.range = asRange(state.addition.range);
      if (d.message !== problem.raw) d.code = problem.code;
      return d;
    });
    for (const [line, failure] of state.results) {
      if (failure) items.push(diagnostic(state.doc, line, why.failure(failure)));
    }
    diagnostics.set(state.doc.uri, items);
    lenses.fire();
  }
  async function inspect(state) {
    if (!workspace.isTrusted || !state.current()) return;
    try {
      const index = state.group ? await core.inspectProject(cli(), state.group, key(state.doc), state.controller.signal) :
        await core.request(cli(), state.source, 'inspect', undefined, state.controller.signal);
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
  function schedule(doc, project) {
    clear(doc);
    if (!eligible(doc) || !workspace.isTrusted || !core.validPath(cli())) return;
    const state = { ...core.snapshot(doc), controller: new AbortController(), problems: [], results: new Map(),
      group: project };
    states.set(key(doc), state);
    state.timer = setTimeout(() => analyze(state), 320);
    lenses.fire();
  }
  function analyze(state) {
    clearTimeout(state.timer);
    return state.analysis ??= inspect(state);
  }
  const folderFor = uri => uri.scheme === 'file' ? workspace.getWorkspaceFolder(uri) : undefined;
  const buffers = docs => docs.map(doc => ({ uri: key(doc), text: doc.getText() }));
  function tracked(folder) {
    if (!folder || !workspace.isTrusted || !core.validPath(cli()) || selections.get(key(folder)) === null) return false;
    try {
      return !!fs.lstatSync(Uri.joinPath(folder.uri, 'qwain.toml').fsPath, { throwIfNoEntry: false });
    } catch { return false; }
  }
  function inFolder(folder, uri) {
    return folder && folderFor(uri)?.uri.toString() === key(folder) &&
      core.projectPath(Uri.joinPath(folder.uri, 'qwain.toml').toString(), uri.toString());
  }
  function rebuild(folder) {
    const id = key(folder);
    const previous = folders.get(id);
    previous?.controller.abort();
    folders.delete(id);
    const docs = workspace.textDocuments.filter(d => eligible(d) && !group?.members.has(key(d)) && inFolder(folder, d.uri));
    let next;
    if (docs.length && tracked(folder)) {
      next = core.diskProject(folder.uri.fsPath, selections.get(id),
        path => Uri.joinPath(folder.uri, path).toString(), buffers(docs));
      next.session = previous?.session || core.projectSession();
      folders.set(id, next);
    } else previous?.session.dispose();
    for (const doc of docs) schedule(doc, next);
    lenses.fire();
  }
  function restart() {
    group?.controller.abort();
    if (!entry || entry !== group?.entry || !workspace.isTrusted || !core.validPath(cli())) manual.dispose();
    group = undefined;
    for (const g of folders.values()) { g.controller.abort(); g.session.dispose(); }
    folders.clear();
    const docs = workspace.textDocuments.filter(eligible);
    if (entry && workspace.isTrusted && core.validPath(cli()) && docs.some(d => key(d) === entry)) {
      group = core.openProject(entry, buffers(docs.filter(d => core.projectPath(entry, key(d)))));
      group.session = manual;
    }
    for (const folder of workspace.workspaceFolders || []) {
      if (folder.uri.scheme === 'file') rebuild(folder);
    }
    for (const doc of docs) {
      if (group?.members.has(key(doc))) schedule(doc, group);
      else if (!inFolder(folderFor(doc.uri), doc.uri)) schedule(doc);
    }
    lenses.fire();
  }
  function refresh(doc, opened = false) {
    if (core.projectPath(entry, key(doc))) return restart();
    const folder = folderFor(doc.uri);
    const active = folder && folders.get(key(folder));
    // A closed manifest module is already in the snapshot. Opening the
    // same text adds a buffer without invalidating the caller's recording.
    const member = opened && active?.members.get(key(doc));
    if (member && workspace.isTrusted && !active.buffers.has(member.uri) && doc.getText() === member.text) {
      active.buffers.set(member.uri, member);
      return schedule(doc, active);
    }
    if (inFolder(folder, doc.uri) && (active || tracked(folder))) rebuild(folder);
    else schedule(doc);
  }
  function changed(uri) {
    if (!workspace.isTrusted || !core.validPath(cli())) return;
    const folder = folderFor(uri);
    if (!folder) return;
    const active = folders.get(key(folder));
    if (uri.toString() === Uri.joinPath(folder.uri, 'qwain.toml').toString() ||
        active && (active.members.has(uri.toString()) || !active.entries && inFolder(folder, uri))) {
      rebuild(folder);
    }
  }
  const watcher = workspace.createFileSystemWatcher('**/{qwain.toml,*.qw,*.qwain}');
  subs.push(watcher, watcher.onDidCreate(changed), watcher.onDidDelete(changed), watcher.onDidChange(changed),
    workspace.onDidChangeWorkspaceFolders(() => restart()),
    workspace.onDidOpenTextDocument(doc => { if (eligible(doc)) refresh(doc, true); }),
    workspace.onDidChangeTextDocument(e => { if (eligible(e.document) && e.contentChanges.length) refresh(e.document); }),
    workspace.onDidCloseTextDocument(doc => {
      if (doc.uri.scheme === 'qwain-preview') forget(previews.get(key(doc)));
      else if (states.has(key(doc))) {
        const previous = states.get(key(doc)).group;
        clear(doc);
        if (group?.members.has(key(doc))) {
          if (entry === key(doc)) entry = undefined;
          restart();
        } else if (previous && folderFor(doc.uri)) rebuild(folderFor(doc.uri));
      }
    }),
    workspace.onDidGrantWorkspaceTrust(() => restart()),
    workspace.onDidChangeConfiguration(e => { if (e.affectsConfiguration('qwain.cliPath')) { manual.dispose(); restart(); } }));
  function asRange({ start, end }) {
    return new Range(start.line, start.character, end.line, end.character);
  }
  function symbol(doc, pos) {
    const state = states.get(key(doc));
    if (state?.current() && workspace.isTrusted) return core.symbolAt(state.index, state.source, pos);
  }
  function location(doc, use) {
    return new vscode.Location(use.uri ? Uri.parse(use.uri) : doc.uri, asRange(use.range));
  }
  subs.push(languages.registerDefinitionProvider(selector, {
    provideDefinition(doc, pos) {
      const hit = symbol(doc, pos);
      if (hit) return location(doc, hit.symbol.uses[0]);
    }
  }), languages.registerReferenceProvider(selector, {
    provideReferences(doc, pos, context) {
      const hit = symbol(doc, pos);
      return hit?.symbol.uses.slice(context.includeDeclaration ? 0 : 1)
        .map(use => location(doc, use)) || [];
    }
  }), languages.registerDocumentSymbolProvider(selector, {
    provideDocumentSymbols(doc) {
      const state = states.get(key(doc));
      if (!state?.current() || !workspace.isTrusted) return [];
      const kinds = { type: vscode.SymbolKind.Struct, function: vscode.SymbolKind.Function };
      return core.symbols(state.index, state.source).filter(s => !s.imported).map(s => {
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
      if (!state?.current() || !workspace.isTrusted) return;
      const index = state.index;
      const origin = core.originAt(index, state.source, doc.offsetAt(pos));
      if (origin) return new vscode.Hover(new vscode.MarkdownString().appendCodeblock(origin.label, 'text'), asRange(origin.range));
      const info = core.symbolHover(index, core.symbolAt(index, state.source, pos));
      if (info) return new vscode.Hover(new vscode.MarkdownString().appendCodeblock(info.label, 'qwain'), asRange(info.range));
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
        if (canOffer() && installed !== cli()) {
          add(1, 'Use installed Qwain…', 'useInstalled');
          result[1].command.tooltip = installed;
        }
        return result;
      }
      if (!state?.index) return [];
      for (const fn of state.index.functions) {
        for (const line of fn.examples) {
          if (!result.length) add(1, '$(run-all) Run all examples', 'test');
          const failed = state.results.get(line);
          add(line, failed ? '$(error) Failed · Run' : state.results.has(line) ? '$(pass) Passed · Run' : '$(play) Run', 'test', line);
          add(line, 'Why?', 'why', line);
          if (failed && !state.index.project) add(line, 'Preview fix…', 'fix');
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
  async function selectCall(state, run, first) {
    const index = state.index || await run('inspect');
    const items = index.functions.flatMap(fn => fn.examples.map(n => ({
      label: `${fn.name} · L${n}`, description: state.doc.lineAt(n - 1).text.trim(),
      query: '@' + n, fn: fn.name
    })));
    if (!first) {
      const current = window.activeTextEditor;
      const cursor = current?.document === state.doc && current.selection.active.line + 1;
      const match = items.find(item => item.query === '@' + cursor);
      if (match) return match.query;
    }
    const fn = items.find(item => item.query === first)?.fn;
    const choices = items.filter(item => (!fn || item.fn === fn) && item.query !== first);
    if (choices.length) {
      const picked = await window.showQuickPick([...choices, { label: 'Enter a call…' }],
        { title: first ? 'Compare with another call to the same function' : 'Which result should Qwain explain?' });
      if (!picked) return;
      if (picked.query) return picked.query;
    }
    return window.showInputBox({ prompt: first ? 'Enter another call to the same function' : 'Enter a pure Qwain call',
      value: first && !first.startsWith('@') ? first : '', placeHolder: 'shipping(50)' });
  }
  async function explain(state, selection, run, compare, controller) {
    // Explicit selectors let commands use the same path as the interactive picker.
    const pair = compare && Array.isArray(selection) ? selection : undefined;
    if (pair) selection = pair[0];
    const first = typeof selection === 'number' ? '@' + selection : selection || await selectCall(state, run);
    if (!first) return;
    const second = compare && (pair ? pair[1] : await selectCall(state, run, first));
    if (compare && !second) return;
    const report = compare ? await run('compare', [first, second]) : await run('views', first);
    const reports = compare ? [report.left, report.right] : [report];
    const steps = reports.flatMap(r => r.steps);
    const { html, page, trials } = why.render(report, state.index?.project?.modules);
    const answers = new Map();
    let running = false;
    panel?.view.dispose();
    const title = compare ? 'Why? · Compare · ' : 'Why? · ';
    const view = window.createWebviewPanel('qwain.why', title + reports[0].function,
      vscode.ViewColumn.Beside, { enableScripts: true, localResourceRoots: [] });
    panel = { view, doc: state.doc };
    view.onDidDispose(() => {
      controller.abort();
      if (panel?.view === view) panel = undefined;
    });
    view.webview.onDidReceiveMessage(async i => {
      if (!current(state) || panel?.view !== view) return;
      if (i?.page) {
        const reply = page(i.page);
        if (reply) await view.webview.postMessage(reply);
        return;
      }
      if (i === 'compare') return commands.executeCommand('qwain.compare', state.doc.uri, state.version, first);
      if (Number.isSafeInteger(i?.trial)) {
        const trial = i.trial;
        if (running || !trials[trial]) return;
        running = true;
        let result;
        try {
          if (!answers.has(trial)) {
            const probe = await run('views', trials[trial].call);
            answers.set(trial, trials[trial].call + ' → ' + why.value(probe.actual));
          }
          result = answers.get(trial);
        } catch (e) {
          result = core.commandError(e.message);
        } finally { running = false; }
        if (current(state) && panel?.view === view) {
          await view.webview.postMessage({ trial, result });
        }
        return;
      }
      if (!Number.isSafeInteger(i)) return;
      if (i === -1 && !compare && !state.index?.project && report.status === 'failed') {
        return commands.executeCommand('qwain.fix', state.doc.uri, state.version);
      }
      const step = steps[i];
      if (!step) return;
      const uri = step.module ? state.index?.project?.modules.get(step.module)?.uri : key(state.doc);
      if (uri) await visit(state, uri, step.line, vscode.ViewColumn.One);
    });
    view.webview.html = html;
  }
  async function visit(state, uri, line, viewColumn) {
    assertCurrent(state);
    const member = state.group?.members.get(uri);
    if (uri !== key(state.doc) && !member) return;
    const target = states.get(uri)?.doc || await workspace.openTextDocument(Uri.parse(uri));
    if (!current(state) || target.isClosed || target.getText() !== (member?.text ?? state.source) ||
        line < 1 || line > target.lineCount) return;
    await window.showTextDocument(target, { viewColumn, selection: target.lineAt(line - 1).range });
  }
  function current(state) {
    return workspace.isTrusted && state.current() && states.get(key(state.doc)) === state;
  }
  function assertCurrent(state) {
    if (!current(state)) throw new Error(core.stale);
  }
  function register(name, fn) {
    subs.push(commands.registerCommand('qwain.' + name, async (...args) => {
      try {
        if (!workspace.isTrusted) throw new Error('Qwain commands require a trusted workspace.');
        return await fn(...args);
      } catch (e) {
        if (e.name === 'AbortError') return;
        void window.showErrorMessage('Qwain · ' + core.commandError(e.message));
      }
    }));
  }
  register('applyFix', uri => finish(uri, true));
  register('useProject', () => {
    const doc = window.activeTextEditor?.document;
    if (!eligible(doc) || !core.projectPath(key(doc), key(doc))) throw new Error('Open the project entry file first.');
    if (!core.validPath(cli())) throw new Error(core.setup);
    entry = key(doc);
    restart();
    window.setStatusBarMessage('Qwain project · ' + doc.fileName, 5000);
  });
  register('closeProject', () => {
    const folder = window.activeTextEditor && folderFor(window.activeTextEditor.document.uri);
    if (folder) selections.set(key(folder), null);
    entry = undefined;
    restart();
  });
  register('selectEntry', async () => {
    const local = workspace.workspaceFolders?.filter(f => f.uri.scheme === 'file') || [];
    const folder = (window.activeTextEditor && folderFor(window.activeTextEditor.document.uri)) ||
      (local.length === 1 ? local[0] : await window.showWorkspaceFolderPick());
    if (!folder || folder.uri.scheme !== 'file') return;
    const active = folders.get(key(folder));
    const entries = active?.entries || (await core.request(cli(), '', 'workspace', { dir: folder.uri.fsPath, list: true })).entries;
    const chosen = await window.showQuickPick(entries.map(item => ({ label: item.name, description: item.path })),
      { title: 'Choose a Qwain project entry' });
    if (!chosen || !workspace.isTrusted) return;
    const next = await core.request(cli(), '', 'workspace', { dir: folder.uri.fsPath, name: chosen.label });
    if (next.entry !== chosen.description || !workspace.isTrusted) throw new Error(core.stale);
    selections.set(key(folder), chosen.label);
    entry = undefined;
    restart();
    await window.showTextDocument(Uri.joinPath(folder.uri, chosen.description));
  });
  register('testProject', async () => {
    const doc = window.activeTextEditor?.document;
    const state = doc && states.get(key(doc));
    if (!state?.group) throw new Error('Open a Qwain project first.');
    await analyze(state);
    assertCurrent(state);
    if (!state.index?.project) throw new Error('Choose a file in the checked project.');
    const report = await state.group.session.tests.send(cli(), state.group);
    assertCurrent(state);
    for (const row of report.files) {
      const member = [...state.group.members.values()].find(m => m.path === row.path);
      const other = member && states.get(member.uri);
      if (other?.group !== state.group) continue;
      await analyze(other);
      assertCurrent(state);
      assertCurrent(other);
      other.runProblem = undefined;
      other.results.clear();
      for (const n of row.passed) other.results.set(n, null);
      for (const failure of row.failures) other.results.set(failure.line, failure);
      publish(other);
    }
    const summary = report.passed + '/' + report.total + ' passed · ' +
      report.executed + ' executed · ' + report.reused + ' reused';
    const failed = report.files.flatMap(row => row.failures.map(f => ({ path: row.path, line: f.line })));
    if (failed.length) {
      const items = failed.map(f => ({ label: f.path + ':' + f.line, ...f }));
      void window.showQuickPick(items, { title: summary }).then(choice => {
        if (!choice || states.get(key(doc)) !== state) return;
        const member = [...state.group.members.values()].find(m => m.path === choice.path);
        if (member) void visit(state, member.uri, choice.line).catch(() => {});
      });
    } else window.setStatusBarMessage('Qwain · ' + summary, 7000);
    lenses.fire();
    return { passed: report.passed, total: report.total, executed: report.executed, reused: report.reused };
  });
  register('impact', async () => {
    const editor = window.activeTextEditor;
    const state = editor && states.get(key(editor.document));
    if (!state?.group) throw new Error('Run Qwain: Use Active File as Project Entry first.');
    await analyze(state);
    assertCurrent(state);
    const fn = symbol(state.doc, editor.selection.active)?.symbol.fn;
    if (!fn) throw new Error('Place the cursor on a function name or a call in the project.');
    const choice = fn.defaults.length ? await window.showQuickPick([
      { label: 'All callers' }, ...fn.defaults.map(param => ({ label: 'Change default for ' + param, param }))
    ], { title: fn.id }) : {};
    if (!choice) return;
    assertCurrent(state);
    const result = await core.projectRun(cli(), state.index, 'impact',
      { id: fn.id, param: choice.param }, state.controller.signal);
    assertCurrent(state);
    const row = await window.showQuickPick(result.impact.map(item => ({
      label: item.chain.join(' → '), description: item.path + ':' + item.line, item
    })), { title: 'Review these functions and their examples' });
    if (!row) return;
    assertCurrent(state);
    const target = [...state.group.members.values()].find(m => m.path === row.item.path);
    if (target) await visit(state, target.uri, row.item.line);
  });
  register('discardFix', uri => finish(uri, false));
  async function connect(file) {
    if (!workspace.isTrusted) return;
    await core.request(file, 'fn check() -> int:\n\treturn 0\n', 'inspect');
    if (!workspace.isTrusted) return;
    await workspace.getConfiguration('qwain').update('cliPath', file, vscode.ConfigurationTarget.Global);
  }
  register('useInstalled', async () => {
    if (!canOffer()) throw new Error(core.setup);
    const choice = await window.showInformationMessage('Run the installed Qwain CLI?', {
      modal: true, detail: installed + '\nQwain will send open Qwain buffers to this local executable in trusted workspaces.'
    }, 'Use Qwain');
    if (choice === 'Use Qwain' && canOffer()) await connect(installed);
  });
  register('selectCli', async () => {
    const picked = await window.showOpenDialog({ title: 'Select a trusted Qwain executable', canSelectMany: false });
    if (!picked) return;
    await connect(picked[0].fsPath);
  });
  for (const name of ['test', 'why', 'compare', 'fix']) {
    register(name, async (uri, version, line) => {
      const doc = uri ? workspace.textDocuments.find(d => key(d) === uri.toString()) : window.activeTextEditor?.document;
      if (!eligible(doc)) throw new Error('Open a .qw or .qwain document first.');
      if (!core.validPath(cli())) throw new Error(core.setup);
      const state = states.get(key(doc));
      if (!state || version !== undefined && state.version !== version) throw new Error(core.stale);
      if (state.group) {
        await analyze(state);
        assertCurrent(state);
        if (!state.index) throw new Error(state.problems[0] || state.setupProblem || core.stale);
      }
      const action = { doc, controller: new AbortController() };
      actions.add(action);
      async function run(mode, arg) {
        assertCurrent(state);
        const result = state.index?.project ?
          await core.projectRun(cli(), state.index, mode, arg, action.controller.signal) :
          await core.request(cli(), state.source, mode, arg, action.controller.signal);
        assertCurrent(state);
        return result;
      }
      try {
        if (name === 'fix') return await preview(state, run);
        if (name === 'why' || name === 'compare') {
          return await explain(state, line, run, name === 'compare', action.controller);
        }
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
