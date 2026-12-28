'use strict';
const vscode = require('vscode');
const core = require('./core.cjs');
const repair = require('./repair.cjs');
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
  // clear() still needs the diagnostic collection while shutting down.
  subs.push({ dispose() {
    group?.controller.abort();
    for (const g of folders.values()) { g.controller.abort(); g.session.dispose(); }
    for (const state of [...states.values()]) clear(state.doc);
    previews.clear();
  }}, diagnostics, lenses);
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
      const related = core.relatedExamples(problem, state.conflict, state.doc.lineCount);
      if (related.length) d.relatedInformation = related.map(({ line, message }) =>
        new vscode.DiagnosticRelatedInformation(new vscode.Location(state.doc.uri, state.doc.lineAt(line).range), message));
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
        state.conflict = e.conflict;
        if (e.core && e.message.startsWith('deps.missing ')) state.group?.checkRestore?.(e.message);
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
  function under(folder, uri) {
    return core.projectPath(Uri.joinPath(folder.uri, 'qwain.toml').toString(), uri.toString());
  }
  function inFolder(folder, uri) {
    return folder && folderFor(uri)?.uri.toString() === key(folder) && under(folder, uri);
  }
  function rebuild(folder) {
    const id = key(folder);
    const previous = folders.get(id);
    previous?.controller.abort();
    folders.delete(id);
    // VS Code assigns diagnostics to the closest folder. A parent manifest
    // may still import a file that has an unsaved buffer in a nested folder.
    const overlays = workspace.textDocuments.filter(d => eligible(d) && under(folder, d.uri));
    const docs = overlays.filter(d => !group?.members.has(key(d)) && folderFor(d.uri)?.uri.toString() === id);
    let next;
    if (docs.length && tracked(folder)) {
      next = core.diskProject(folder.uri.fsPath, selections.get(id),
        path => Uri.joinPath(folder.uri, path).toString(), buffers(overlays));
      next.session = previous?.session || core.projectSession();
      // The first restore can finish before the editor starts delivering
      // file events. Recheck a missing package once per snapshot, shared by
      // all open documents. Only the CLI gets to read the project.
      next.checkRestore = problem => {
        delete next.checkRestore;
        const signal = next.controller.signal;
        const timer = setTimeout(async () => {
          if (signal.aborted || !tracked(folder)) return;
          try {
            await core.request(cli(), '', 'workspace', { dir: folder.uri.fsPath, name: selections.get(id) }, signal);
          } catch (e) {
            if (!e.core || e.message === problem) return;
          }
          if (!signal.aborted && folders.get(id) === next) rebuild(folder);
        }, 1200);
        signal.addEventListener('abort', () => clearTimeout(timer), { once: true });
      };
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
  function refreshParents(uri, owner, opened) {
    for (const folder of workspace.workspaceFolders || []) {
      if (folder.uri.scheme !== 'file' || key(folder) === owner?.uri.toString()) continue;
      const active = folders.get(key(folder));
      if (!active || !under(folder, uri)) continue;
      const member = active.members.get(uri.toString());
      if (member && opened && opened.getText() === member.text) active.buffers.set(member.uri, member);
      else if (member || !active.entries) rebuild(folder);
    }
  }
  function refresh(doc, opened = false) {
    if (core.projectPath(entry, key(doc))) return restart();
    const folder = folderFor(doc.uri);
    refreshParents(doc.uri, folder, opened && doc);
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
    refreshParents(uri, folder);
    if (!folder) return;
    const active = folders.get(key(folder));
    if (uri.toString() === Uri.joinPath(folder.uri, 'qwain.toml').toString() ||
        uri.toString() === Uri.joinPath(folder.uri, 'qwain.lock').toString() ||
        active && (active.members.has(uri.toString()) || !active.entries && inFolder(folder, uri))) {
      rebuild(folder);
    }
  }
  // A directory move or deletion may report just the directory. A missing
  // project has no member list yet, so watch for its restoration as well.
  function packageTree(uri) {
    if (!workspace.isTrusted || !core.validPath(cli())) return;
    for (const folder of workspace.workspaceFolders || []) {
      const active = folders.get(key(folder));
      if (!active) continue;
      const root = Uri.joinPath(folder.uri, 'vendor').toString();
      const target = uri.toString();
      if (target !== root && !target.startsWith(root + '/')) continue;
      const suffix = target.slice(root.length);
      if (!/^(?:\/[A-Za-z_]\w*)*$/.test(suffix)) continue;
      if (!active.entries || [...active.pinned].some(p => p.startsWith('vendor' + suffix + '/'))) rebuild(folder);
    }
  }
  for (const pattern of ['**/vendor', '**/vendor/**']) {
    const tree = workspace.createFileSystemWatcher(pattern, false, true, false);
    subs.push(tree, tree.onDidCreate(packageTree), tree.onDidDelete(packageTree));
  }
  const watcher = workspace.createFileSystemWatcher('**/{qwain.toml,qwain.lock,*.qw,*.qwain}');
  subs.push(watcher, watcher.onDidCreate(changed), watcher.onDidDelete(changed), watcher.onDidChange(changed),
    workspace.onDidChangeWorkspaceFolders(() => restart()),
    workspace.onDidOpenTextDocument(doc => { if (eligible(doc)) refresh(doc, true); }),
    workspace.onDidChangeTextDocument(e => { if (eligible(e.document) && e.contentChanges.length) refresh(e.document); }),
    workspace.onDidCloseTextDocument(doc => {
      if (previews.has(key(doc))) forget(previews.get(key(doc)));
      else if (states.has(key(doc))) {
        const previous = states.get(key(doc)).group;
        clear(doc);
        if (group?.members.has(key(doc))) {
          if (entry === key(doc)) entry = undefined;
          restart();
        } else {
          const owner = folderFor(doc.uri);
          refreshParents(doc.uri, owner);
          if (previous && owner) rebuild(owner);
        }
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
          if (failed) {
            add(line, 'Preview fix…', 'fix', line);
            add(line, 'Explain fixes…', 'explainFixes', line);
            add(line, 'Ask models…', 'askModels', line);
          }
        }
      }
      return result;
    }
  }));

  const contents = {
    provideTextDocumentContent(uri) {
      const item = previews.get(uri.toString());
      if (item) return item.left.toString() === uri.toString() ? item.view.before : item.view.text;
    }
  };
  for (const scheme of ['qwain-preview', 'qwain-proposal', 'qwain-choice', 'qwain-tie']) {
    subs.push(workspace.registerTextDocumentContentProvider(scheme, contents));
  }
  function forget(item) {
    if (!item) return;
    previews.delete(item.left.toString());
    previews.delete(item.right.toString());
  }
  function progress(controller, title, run) {
    return window.withProgress({ location: vscode.ProgressLocation.Notification, title, cancellable: true },
      async (_, token) => {
        const cancel = token.onCancellationRequested(() => controller.abort());
        try {
          if (token.isCancellationRequested) controller.abort();
          controller.signal.throwIfAborted();
          const value = await run();
          controller.signal.throwIfAborted();
          return value;
        } finally { cancel.dispose(); }
      });
  }
  async function failedLine(state, run) {
    const report = await run('test');
    recordResults(state, report);
    if (!report.failures.length) {
      void window.showInformationMessage(report.passed.length ? 'All examples pass.' : 'Add an inline example first.');
      return;
    }
    if (report.failures.length === 1) return report.failures[0].line;
    const choices = report.failures.map(f => ({ label: 'L' + f.line + ' · ' + why.failure(f), line: f.line }));
    return (await window.showQuickPick(choices, { title: 'Which failure should the edit explain?' }))?.line;
  }
  async function pickReview(state, file) {
    file ??= (await window.showOpenDialog({ title: 'Choose review.json from qwain repair --out',
      canSelectMany: false, filters: { 'Qwain review': ['json'] } }))?.[0];
    if (!file) return;
    assertCurrent(state);
    if (file.scheme !== 'file' || file.authority) throw new Error('Choose a local review.json file.');
    const result = await repair.saved(state, file.fsPath);
    assertCurrent(state);
    return result;
  }
  async function paste(state, line, sites, answer) {
    assertCurrent(state);
    const target = sites[0].path ? sites[0].path + ':' + sites[0].target : sites[0].target;
    const text = answer ?? await window.showInputBox({
      title: `Qwain · Review a proposal for example L${line}`,
      prompt: 'Paste the agent’s JSON. You can inspect the diff before checking it.',
      placeHolder: JSON.stringify({ target, replace: 'expression' })
    });
    if (text === undefined) return;
    assertCurrent(state);
    return repair.proposal(state, sites, text);
  }
  function option(fix) {
    return { label: `${fix.path || 'L'}${fix.path ? ':' : ''}${fix.line}  ${fix.original} → ${fix.replacement}`, fix };
  }
  function canCompare(state) {
    return state.index.functions.some(f => f.canDistinguish);
  }
  async function explainFixes(state, run, line) {
    line ??= await failedLine(state, run);
    if (line === undefined) return;
    const binary = cli();
    const report = await run('repair', { line, explain: true });
    const choices = repair.explanations(state, report, line);
    const limit = report.limited ? ' · Search limit reached' : '';
    if (!choices.length) return window.showInformationMessage('No alternatives checked.' + limit);
    const chosen = await window.showQuickPick(choices, {
      title: 'Qwain · ' + report.failure.function + ' L' + line + ' · ' + choices.length + ' trials' + limit,
      placeHolder: 'Choose a passing change for a checked diff, or inspect a failure',
      matchOnDetail: true, matchOnDescription: true
    });
    if (!chosen) return;
    sameEditor({ state, binary });
    if (!chosen.fix) return window.showInformationMessage(chosen.description, { modal: true, detail: chosen.detail });
    await state.index.project?.confirmDisk?.(binary, state.controller.signal);
    sameEditor({ state, binary });
    const result = await repair.replay(state, line, chosen.fix, run);
    sameEditor({ state, binary });
    return checkedDiff(state, result.fix, result.report);
  }
  async function preview(state, run, arg, saved, answer) {
    let report, fixes, line, sites;
    if (saved) {
      const review = await pickReview(state, arg);
      if (!review) return;
      ({ line, fixes, sites } = review);
    } else {
      if (state.addition && arg === undefined) {
        return showDiff(state, state.addition.fix, 'Qwain · ' + state.addition.title + ' · type checked');
      }
      line = arg ?? await failedLine(state, run);
      if (line === undefined) return;
      report = await run('repair', { line });
      fixes = repair.candidates(state, report, line);
      sites = report.sites;
      if (!sites.length) {
        void window.showInformationMessage('No editable expression contributed to this failure.');
        return;
      }
      if (!fixes.length && !await window.showInformationMessage(
        `No match in ${report.probes} trials.`, 'Try a proposal…')) return;
    }
    if (!fixes.length || saved && answer !== undefined) {
      const fix = await paste(state, line, sites, answer);
      if (!fix) return;
      fixes = [fix];
      saved = true;
    }
    const choices = fixes.map(option);
    if (!saved && canCompare(state) && fixes.length >= 2 && fixes.length <= core.maxRepairs) {
      choices.unshift({ label: fixes.length === 2 ? 'Compare both fixes on a new input' :
        `Compare all ${fixes.length} fixes on new inputs`, compare: true });
    }
    const chosen = choices.length === 1 ? choices[0] : await window.showQuickPick(choices, { title: 'Choose a candidate to preview' });
    if (!chosen) return;
    if (chosen.compare) {
      assertCurrent(state);
      return compareChecked(state, cli(), fixes.map(fix => ({ fix, report })));
    }
    const { fix } = chosen;
    if (saved) {
      const title = `Qwain · ${fix.path || state.doc.fileName.split(/[\\/]/).pop()}:${fix.line} · Unchecked proposal`;
      return showDiff(state, fix, title, { line });
    }
    return checkedDiff(state, fix, report);
  }
  const credit = origin => origin ? ' · #' + origin.number + ' ' + origin.label : '';
  async function checkedDiff(state, fix, report, origin) {
    const location = fix.path ? fix.path + ':' + fix.line : 'L' + fix.line;
    const hint = repair.traceHint(fix);
    const title = `Qwain · ${hint ? 'Review inputs · ' : ''}${report.failure.function} L${report.failure.line} → ${location} · ${report.total} passed in both interpreters`;
    await showDiff(state, fix, title + credit(origin), { total: report.total, report, origin });
    if (hint && current(state)) void window.showWarningMessage('Qwain · ' + hint);
  }
  async function showDiff(state, fix, title, options = {}) {
    const { total, line, question } = options;
    assertCurrent(state);
    // Keep a clean source tab alive even if it originally opened in preview mode.
    await window.showTextDocument(state.doc, { preview: false });
    assertCurrent(state);
    const edit = options.edit ?? (total || line ? repair.resolve(state, fix) :
      { ...core.change(state.source, fix), uri: key(state.doc), before: state.source });
    const id = ++previewId;
    const scheme = question ? (question.example ? 'qwain-choice' : 'qwain-tie') : line ? 'qwain-proposal' : 'qwain-preview';
    const comparable = options.report && canCompare(state);
    const canAdd = question && !question.answers?.length && question.checked.length < core.maxRepairs;
    const prefix = comparable ? 'repair-' : canAdd ? 'open-' : '';
    const uri = side => Uri.parse(`${scheme}:/${id}/${prefix}${side}.qw`);
    const left = uri('before'), right = uri('proposed');
    const view = edit.caller ? repair.previewFiles(edit, edit.caller, false) : edit;
    const item = { ...options, left, right, title, state, edit, view, fix, binary: cli() };
    previews.set(left.toString(), item);
    previews.set(right.toString(), item);
    try {
      await commands.executeCommand('vscode.diff', left, right, title, { preview: true });
      assertCurrent(state);
      window.setStatusBarMessage(question ? title + (canAdd ? ' · Add Fix…' : '') +
        (question.example ? ' · Answer Question…' : '') + ' · Reject All' :
        line ? 'Qwain · Review the expression. Check Proposal runs the examples on a copy.' :
        comparable ? 'Qwain · Compare Fixes with another proposal, apply, or close to discard.' :
        total ? 'Qwain · Apply to the buffer and rerun examples, or close to discard.' :
        'Qwain · Use the check mark to apply this edit or close the diff to discard it.', 8000);
    } catch (e) {
      forget(item);
      throw e;
    }
  }
  async function checkProposal({ state, line, fix, binary, checked, name }) {
    const action = { doc: state.doc, controller: new AbortController() };
    actions.add(action);
    try {
      const result = await progress(action.controller, 'Qwain · Checking proposal', async () => {
        await state.index.project?.confirmDisk?.(binary, action.controller.signal);
        assertCurrent(state);
        if (cli() !== binary) throw new Error(core.stale);
        return repair.replaySaved(state, line, fix, (mode, arg) =>
          core.request(binary, state.source, mode, arg, action.controller.signal, state.index.project));
      });
      assertCurrent(state);
      if (cli() !== binary) throw new Error(core.stale);
      if (checked) return compareChecked(state, binary, [...checked, result], name);
      return checkedDiff(state, result.fix, result.report);
    } finally { actions.delete(action); }
  }
  function activePreview(uri) {
    const item = previews.get((uri || window.activeTextEditor?.document.uri)?.toString());
    if (!item) throw new Error(core.stale);
    const { left, right } = item;
    const tab = window.tabGroups.all.flatMap(group => group.tabs).find(t =>
      t.input instanceof vscode.TabInputTextDiff && t.input.modified.toString() === right.toString() &&
      t.input.original.toString() === left.toString());
    if (!tab) throw new Error(core.stale);
    return { item, tab };
  }
  async function closePreview(item) {
    const { tab } = activePreview(item.right);
    forget(item);
    if (!await window.tabGroups.close(tab)) throw new Error('Close the diff and open a fresh preview.');
  }
  function sameEditor({ state, binary }) {
    assertCurrent(state);
    if (cli() !== binary) throw new Error(core.stale);
  }
  async function compareFixes(uri, input, adding = false) {
    const { item } = activePreview(uri);
    sameEditor(item);
    const { state, binary, question } = item;
    if (!!question !== adding || question?.answers?.length ||
        question?.checked.length >= core.maxRepairs) throw new Error(core.stale);
    const checked = question?.checked ?? [{ fix: item.fix, report: item.report, origin: item.origin }];
    const { report } = checked[0];
    if (!report || !canCompare(state)) throw new Error('Start from a checked repair with a supported function.');
    const line = report.failure.line;
    const alternatives = repair.candidates(state, report, line).filter(f => !checked.some(c => c.fix === f));
    const selected = input !== undefined ? { paste: typeof input === 'string' } :
      await window.showQuickPick([...alternatives.map(option),
        { label: 'Paste a proposal…', paste: true }, { label: 'Open a saved review…' }],
      { title: `Choose fix ${checked.length + 1} for the same failing example` });
    if (!selected) return;
    sameEditor(item);
    let fix = selected.fix;
    if (selected.paste) {
      fix = await paste(state, line, report.sites, input);
    } else if (!fix) {
      const saved = await pickReview(state, input);
      if (!saved) return;
      if (saved.line !== line) throw new Error(`Choose a review of the same example on line ${line}.`);
      if (!saved.fixes.length) fix = await paste(state, line, saved.sites);
      else if (saved.fixes.length === 1) [fix] = saved.fixes;
      else fix = (await window.showQuickPick(saved.fixes.map(option), { title: 'Choose another proposal' }))?.fix;
    }
    if (!fix) return;
    sameEditor(item);
    const next = repair.resolve(state, fix);
    if (checked.some(c => {
      const edit = repair.resolve(state, c.fix);
      return next.uri === edit.uri && next.text === edit.text;
    })) throw new Error('behavior.duplicate_repair');
    await closePreview(item);
    sameEditor(item);
    if (selected.fix) return compareChecked(state, binary, [...checked, { fix, report }], question?.name);
    const where = fix.path ? fix.path + ':' + fix.line + ' · ' : '';
    const resume = () => {
      sameEditor(item);
      return question ? showDiff(state, null, item.title, { question, edit: item.edit }) :
        checkedDiff(state, item.fix, report, item.origin);
    };
    return showDiff(state, fix, `Qwain · Fix ${checked.length + 1} · ${where}Unchecked proposal`,
      { line, checked, name: question?.name, resume });
  }
  async function compareRequest(state, binary, title, run) {
    sameEditor({ state, binary });
    const action = { doc: state.doc, controller: new AbortController() };
    actions.add(action);
    try {
      const { signal } = action.controller;
      const project = state.index.project;
      const result = await progress(action.controller, title, async () => {
        await project?.confirmDisk?.(binary, signal);
        sameEditor({ state, binary });
        const reply = await run((source, mode, arg) => core.request(binary, source, mode, arg, signal, project));
        await project?.confirmDisk?.(binary, signal);
        return reply;
      });
      sameEditor({ state, binary });
      return result;
    } finally { actions.delete(action); }
  }
  async function compareChecked(state, binary, checked, previousName) {
    sameEditor({ state, binary });
    const choices = state.index.functions.filter(f => f.canDistinguish)
      .map(f => ({ label: f.name, description: `L${f.line} · ${f.result}` }));
    if (!choices.length) throw new Error('behavior.unsupported');
    const name = previousName ?? (choices.length === 1 ? choices[0].label : (await window.showQuickPick(choices, {
      title: 'Where should Qwain look for a different answer?', placeHolder: 'Choose a function or method with examples'
    }))?.label);
    if (!name) return false;
    if (checked.length > 2) {
      const group = repair.group(state, checked, name);
      const round = await compareRequest(state, binary, 'Qwain · Comparing fixes',
        run => repair.narrow(state, group, undefined, run));
      return showRound(state, round);
    }
    const pair = repair.pair(state, ...checked);
    let question;
    try {
      question = await compareRequest(state, binary, 'Qwain · Looking for a distinguishing input',
        run => repair.ask(pair, name, run));
    } catch (e) {
      if (!['behavior.no_witness', 'behavior.ambiguous'].includes(e.message)) throw e;
      sameEditor({ state, binary });
      return showRound(state, { ...repair.group(state, checked, name), examples: [], example: null });
    }
    const hint = checked.map(({ fix }) => repair.traceHint(fix)).find(Boolean);
    const where = pair.caller ? pair.caller.path + ' · ' : '';
    await showDiff(state, null, 'Qwain · ' + where + repair.questionText(question), {
      question: { ...question, checked }, edit: repair.previewFiles(pair.left, pair.right, true)
    });
    if (hint && current(state)) void window.showWarningMessage('Qwain · ' + hint);
  }
  function offerExamples(message, examples) {
    const copy = examples.length === 1 ? 'Copy Example' : 'Copy Examples';
    void window.showInformationMessage(message, ...(examples.length ? [copy] : []))
      .then(async choice => {
        if (choice !== copy) return;
        try { await vscode.env.clipboard.writeText(examples.join('\n')); }
        catch { void window.showErrorMessage('Qwain · Could not copy the examples.'); }
      });
  }
  async function showRound(state, question) {
    const { remaining, checked, examples, example, caller } = question;
    if (!remaining.length) {
      return offerExamples('No fix matches your answers. The original is unchanged.', examples);
    }
    const where = caller ? caller.path + ' · ' : '';
    const prompt = example ? repair.questionText(question) : 'No single question found within the search limit';
    const title = `Qwain · ${where}${prompt} · ${remaining.length} of ${checked.length} fixes`;
    await showDiff(state, null, title, { question, edit: repair.comparisons(question) });
    if (!example) offerExamples('Several fixes remain. Add an example to tell them apart.', examples);
    const hint = remaining.map(i => repair.traceHint(checked[i].fix)).find(Boolean);
    if (hint && current(state)) void window.showWarningMessage('Qwain · ' + hint);
  }
  async function answerQuestion(uri, answer) {
    const { item } = activePreview(uri);
    const { state, binary, question } = item;
    if (!question?.example) throw new Error(core.stale);
    sameEditor(item);
    const text = answer ?? await window.showInputBox({
      title: 'Qwain · ' + repair.questionText(question),
      prompt: 'Enter the expected integer. Only fixes that match your answers will remain.',
      validateInput: repair.answerError
    });
    if (text === undefined) return;
    activePreview(item.right);
    const result = await compareRequest(state, binary, 'Qwain · Checking your example',
      run => question.answers ? repair.narrow(state, question, text, run) : repair.decide(question, text, run));
    await closePreview(item);
    sameEditor(item);
    if (!result.fix) {
      if (result.remaining) return showRound(state, result);
      return offerExamples(`Neither fix passes ${result.example}. The original is unchanged.`, [result.example]);
    }
    const hint = repair.traceHint(result.fix);
    const where = result.edit.caller ? result.edit.path + ' + ' + result.edit.caller.path + ' · ' : '';
    const title = `Qwain · ${where}${question.name} · ${result.example.replace(/\s+/g, ' ')} · ${result.total} passed in both interpreters`;
    await showDiff(state, result.fix, title + credit(result.origin), { total: result.total, edit: result.edit });
    if (hint && current(state)) void window.showWarningMessage('Qwain · ' + hint);
  }
  async function finish(uri, command) {
    const { item } = activePreview(uri);
    if (command === 'apply' && item.line) throw new Error('Review the expression and choose Check Proposal first.');
    if (command === 'apply' && item.question) throw new Error('Answer the question before applying a fix.');
    if (command === 'check' && !item.line) throw new Error(core.stale);
    const { state, edit, fix, total, binary } = item;
    await closePreview(item);
    if (command === 'discard') return item.resume?.();
    assertCurrent(state);
    if (cli() !== binary) throw new Error(core.stale);
    if (command === 'check') {
      try { return await checkProposal(item); }
      catch (e) {
        // A bad new proposal should not cost the user the entire comparison.
        // Never restore a preview across a changed editor or project snapshot.
        if (item.resume && e.core && current(state) && cli() === binary) {
          await state.index.project?.confirmDisk?.(binary, state.controller.signal);
          await item.resume();
        }
        throw e;
      }
    }
    // A watcher can lag behind a disk write. Avoid opening an outdated import
    // at all, then check again once both editor buffers are ready.
    const pinned = state.index?.project?.pinned;
    if (pinned?.has(edit.path) || (edit.caller && pinned?.has(edit.caller.path))) {
      throw new Error('This change would edit a pinned module. Use qwain deps preview.');
    }
    if (!states.has(edit.uri) && state.index?.project?.confirmDisk) {
      await state.index.project.confirmDisk(binary, state.controller.signal);
      sameEditor(item);
    }
    const doc = states.get(edit.uri)?.doc || await workspace.openTextDocument(Uri.parse(edit.uri));
    assertCurrent(state);
    if (!eligible(doc) || key(doc) !== edit.uri || doc.getText() !== edit.before) throw new Error(core.stale);
    const target = core.snapshot(doc);
    const editor = await window.showTextDocument(doc, { preview: false });
    assertCurrent(state);
    await state.index?.project?.confirmDisk?.(binary, state.controller.signal);
    assertCurrent(state);
    if (cli() !== binary || editor.document !== doc || !target.current()) throw new Error(core.stale);
    const range = new Range(doc.positionAt(edit.start), doc.positionAt(edit.end));
    if (edit.caller) {
      const { caller } = edit;
      if (key(state.doc) !== caller.uri || state.doc.getText() !== caller.before || state.doc === doc) {
        throw new Error(core.stale);
      }
      const changes = new vscode.WorkspaceEdit();
      changes.replace(doc.uri, range, fix.replacement);
      changes.insert(state.doc.uri, state.doc.positionAt(caller.insert.at), caller.insert.value);
      if (!await workspace.applyEdit(changes)) throw new Error(core.stale);
    } else if (!await editor.edit(builder => {
      builder.replace(range, fix.replacement);
      if (edit.insert) builder.insert(doc.positionAt(edit.insert.at), edit.insert.value);
    })) throw new Error(core.stale);
    // Field additions are static quick fixes. Only a confirmed example repair
    // authorizes running code, and only on the exact bytes shown in the diff.
    if (total) return retest(state, edit, total, binary);
  }
  function recordResults(state, report, line) {
    state.runProblem = undefined;
    if (!line) state.results.clear();
    for (const n of report.passed) state.results.set(n, null);
    for (const row of report.failures) state.results.set(row.line, row);
    publish(state);
  }
  function projectResults(state, report) {
    for (const row of report.files) {
      const member = [...state.group.members.values()].find(m => m.path === row.path);
      const other = member && states.get(member.uri);
      if (other?.group === state.group && current(other)) recordResults(other, row);
    }
  }
  async function retest(previous, edit, total, binary) {
    const state = states.get(key(previous.doc));
    const action = { doc: previous.doc, controller: new AbortController() };
    actions.add(action);
    try {
      if (!state || state === previous || state.doc !== previous.doc || cli() !== binary) throw new Error(core.stale);
      await analyze(state);
      assertCurrent(state);
      if (!state.index) throw new Error(state.problems[0] || core.stale);
      const expected = repair.snapshot(previous, edit);
      repair.match(state, expected);
      const project = state.index.project;
      const report = await progress(action.controller, 'Qwain · Rechecking examples in both interpreters', () => {
        assertCurrent(state);
        if (cli() !== binary) throw new Error(core.stale);
        return core.request(binary, state.source, 'verify', undefined, action.controller.signal, project);
      });
      assertCurrent(state);
      repair.match(state, expected);
      if (project) projectResults(state, report);
      else recordResults(state, report);
      const passed = project ? report.passed : report.passed.length;
      if (passed !== total || (project ? report.total !== total : report.failures.length)) {
        throw new Error('The rerun did not reproduce the preview. Check the example results.');
      }
      window.setStatusBarMessage(`Qwain · Applied · ${passed}/${total} passed in both interpreters`, 7000);
      return { passed, total };
    } catch (e) {
      const reason = e.name === 'AbortError' ? 'Recheck canceled.' : core.commandError(e.message);
      void window.showWarningMessage('Qwain · Edit applied to the buffer. ' + reason);
    } finally { actions.delete(action); }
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
      if (i === -1 && !compare && report.status === 'failed' && Number.isSafeInteger(report.example?.line)) {
        return commands.executeCommand('qwain.fix', state.doc.uri, state.version, report.example.line);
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
  register('checkProposal', uri => finish(uri, 'check'));
  // The editor toolbar can supply an editor group context after the URI.
  register('compareFixes', (uri, proposal) => compareFixes(uri,
    typeof proposal === 'string' || proposal instanceof Uri ? proposal : undefined));
  register('addFix', (uri, proposal) => compareFixes(uri,
    typeof proposal === 'string' || proposal instanceof Uri ? proposal : undefined, true));
  register('rejectFixes', async uri => {
    const { item } = activePreview(uri);
    if (!item.question) throw new Error(core.stale);
    await closePreview(item);
    if (item.question.examples?.length) offerExamples('All fixes discarded.', item.question.examples);
  });
  register('answerQuestion', (uri, text) => answerQuestion(uri, typeof text === 'string' ? text : undefined));
  register('applyFix', uri => finish(uri, 'apply'));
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
  async function pickFolder() {
    const local = workspace.workspaceFolders?.filter(f => f.uri.scheme === 'file') || [];
    return (window.activeTextEditor && folderFor(window.activeTextEditor.document.uri)) ||
      (local.length === 1 ? local[0] : await window.showWorkspaceFolderPick());
  }
  register('reviewDependency', async () => {
    const folder = await pickFolder();
    if (!folder || folder.uri.scheme !== 'file' || !workspace.isTrusted) return;
    if (!core.validPath(cli())) throw new Error(core.setup);
    if (!tracked(folder)) throw new Error('Open a folder with a saved qwain.toml and select a project entry.');
    // Arguments from command URIs never select a version, approve execution
    // or supply an answer or output path.
    return require('./dependency.cjs').review(vscode, folder, {
      cli, progress, entry: () => tracked(folder) ? (selections.get(key(folder)) ?? 'default') : undefined
    });
  });
  register('selectEntry', async () => {
    const folder = await pickFolder();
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
    projectResults(state, report);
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
  register('discardFix', uri => finish(uri, 'discard'));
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
  const ask = require('./ask.cjs').install(vscode, {
    subs, register, cli, actions, sameEditor, progress,
    async present(state, binary, checked) {
      sameEditor({ state, binary });
      if (checked.length > 1 && canCompare(state)) return compareChecked(state, binary, checked);
      const selected = checked.length === 1 ? checked[0] :
        (await window.showQuickPick(checked.map(item => ({ ...option(item.fix), item })),
          { title: 'No supported comparison function. Choose a checked proposal to review.' }))?.item;
      if (!selected) return false;
      sameEditor({ state, binary });
      await checkedDiff(state, selected.fix, selected.report, selected.origin);
    }
  });
  async function findGaps(state, run) {
    const choices = state.index.functions.filter(f => f.canFindGaps)
      .map(f => ({ label: f.name, description: `L${f.line} · ${f.result}` }));
    if (!choices.length) {
      throw new Error('Choose a pure int or bool function with 1–64 examples and no defaults. Check that the CLI matches the extension.');
    }
    const fn = await window.showQuickPick(choices, {
      title: 'Find Missing Examples',
      placeHolder: 'Run examples and probe this function. Choose only code you trust.'
    });
    if (!fn) return;
    const report = await run('gaps', fn.label);
    const summary = `${report.probes} inputs tried · ${report.skipped} skipped` +
      (report.limited ? ' · Search limit reached' : '');
    if (!report.questions.length) {
      return window.showInformationMessage(`Qwain · No missing example found within this search. ${summary}`);
    }
    const row = await window.showQuickPick(report.questions.map(q => ({
      label: q.example, description: `L${q.line}`, detail: q.reason
    })), {
      title: `${fn.label} · ${summary}`,
      placeHolder: 'Select a row to copy it. Replace ? with the result you expect.'
    });
    if (!row) return;
    assertCurrent(state);
    await vscode.env.clipboard.writeText(row.label);
    window.setStatusBarMessage('Qwain · Example copied. Replace ? before running it.', 5000);
  }

  for (const name of ['test', 'why', 'compare', 'gaps', 'fix', 'explainFixes', 'reviewRepair', 'askModels']) {
    register(name, async (uri, version, line, answer) => {
      const doc = uri ? workspace.textDocuments.find(d => key(d) === uri.toString()) : window.activeTextEditor?.document;
      if (!eligible(doc)) throw new Error('Open a .qw or .qwain document first.');
      if (!core.validPath(cli())) throw new Error(core.setup);
      const state = states.get(key(doc));
      if (!state || version !== undefined && state.version !== version) throw new Error(core.stale);
      const reviewing = name === 'gaps' || name === 'fix' || name === 'explainFixes' || name === 'reviewRepair' || name === 'askModels';
      if (state.group || reviewing) {
        await analyze(state);
        assertCurrent(state);
        if (!state.index && !(name === 'fix' && state.addition)) throw new Error(state.problems[0] || state.setupProblem || core.stale);
      }
      const action = { doc, controller: new AbortController() };
      actions.add(action);
      async function run(mode, arg) {
        assertCurrent(state);
        const request = () => state.index?.project ?
          core.projectRun(cli(), state.index, mode, arg, action.controller.signal) :
          core.request(cli(), state.source, mode, arg, action.controller.signal);
        const result = reviewing ? await progress(action.controller, 'Qwain · Checking examples', request) : await request();
        assertCurrent(state);
        return result;
      }
      try {
        if (name === 'gaps') return await findGaps(state, run);
        if (name === 'askModels') {
          const failure = line ?? await failedLine(state, run);
          if (failure !== undefined) await ask(state, failure, run, action.controller.signal);
          return;
        }
        if (name === 'explainFixes') return await explainFixes(state, run, line);
        if (reviewing) return await preview(state, run, line, name === 'reviewRepair', answer);
        if (name === 'why' || name === 'compare') {
          return await explain(state, line, run, name === 'compare', action.controller);
        }
        const report = await run('test', line);
        recordResults(state, report, line);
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
