'use strict';
const core = require('./core.cjs');
const models = require('./models.cjs');
const providers = require('./providers.cjs');

// Two separate, single-use reviews. Sending text to a model does not
// authorize executing a returned expression, even for a local model.
function install(vscode, { subs, register, cli, actions, sameEditor, progress, present }) {
  const { workspace, window, Uri } = vscode;
  const pages = new Map();
  let serial = 0;
  const forget = doc => {
    const key = doc.uri.toString();
    const page = pages.get(key);
    if (!page) return;
    page.controller?.abort();
    page.state.controller.signal.removeEventListener('abort', page.invalidate);
    pages.delete(key);
  };
  for (const scheme of ['qwain-request', 'qwain-replies']) {
    subs.push(workspace.registerTextDocumentContentProvider(scheme, {
      provideTextDocumentContent: uri => pages.get(uri.toString())?.content
    }));
  }
  subs.push(workspace.onDidCloseTextDocument(forget), { dispose() {
    for (const page of pages.values()) forget(page);
  } });

  async function show(item, content, rows) {
    sameEditor(item);
    const uri = Uri.parse((rows ? 'qwain-replies' : 'qwain-request') + ':/' + ++serial + '/' +
      (item.retained?.length ? 'retained-' : '') + (rows ? 'Unchecked proposals.txt' : 'Request to models.txt'));
    const page = { ...item, uri, content, rows, invalidate: () => forget({ uri }) };
    pages.set(uri.toString(), page);
    item.state.controller.signal.addEventListener('abort', page.invalidate, { once: true });
    try {
      const doc = await workspace.openTextDocument(uri);
      sameEditor(item);
      await window.showTextDocument(doc, { preview: true });
      window.setStatusBarMessage(rows ?
        'Qwain · Inspect the expressions, then choose Check Proposals…' :
        'Qwain · Review the full message, then choose Send to Models…', 12000);
    } catch (e) { forget(page); throw e; }
  }

  function active(page) {
    sameEditor(page);
    const doc = window.activeTextEditor?.document;
    if (!doc || pages.get(doc.uri.toString()) !== page ||
        doc.getText().replaceAll('\r\n', '\n') !== page.content.replaceAll('\r\n', '\n')) {
      throw new Error(core.stale);
    }
    page.controller.signal.throwIfAborted();
  }

  function action(name, replies, run) {
    register(name, async () => {
      const page = pages.get(window.activeTextEditor?.document.uri.toString());
      if (!page || page.controller || (replies === undefined ? !page.retained?.length :
          !!page.rows !== replies || page.used)) throw new Error(core.stale);
      const controller = new AbortController();
      const job = { controller, doc: page.state.doc };
      page.controller = controller;
      actions.add(job);
      try {
        active(page);
        await run(page, controller);
      } finally {
        actions.delete(job);
        page.controller = undefined;
      }
    });
  }

  async function recipients(signal) {
    const address = providers.endpoint();
    const kinds = [];
    if (vscode.lm?.selectChatModels) kinds.push({ label: 'VS Code models', detail: 'Providers may process your source remotely.' });
    if (address) kinds.push({ label: 'Ollama', detail: 'List installed models at ' + address, address });
    if (!kinds.length) throw new Error('No supported model service. Check VS Code or the local OLLAMA_HOST.');
    const sources = await window.showQuickPick(kinds, { canPickMany: true,
      title: 'Where should Qwain look for models?', placeHolder: 'Listing models sends no source code.' });
    if (!sources?.length) return;
    const choices = [];
    for (const source of sources) {
      signal.throwIfAborted();
      let found;
      try {
        found = source.address ? await providers.ollamaModels(source.address, signal) :
          await providers.editorModels(vscode);
      } catch {
        signal.throwIfAborted();
      }
      if (!found?.length) {
        void window.showWarningMessage('Qwain · No models available from ' + source.label + '.');
      } else {
        choices.push(...found.map(model => ({ label: model.label, model })));
      }
    }
    if (!choices.length) return;
    signal.throwIfAborted();
    const selected = await window.showQuickPick(choices, { canPickMany: true,
      title: 'Choose up to eight models', placeHolder: 'Each receives the same message once.' });
    if (!selected?.length) return;
    if (selected.length > core.maxRepairs || new Set(selected.map(s => s.model.id)).size !== selected.length) {
      throw new Error('Choose one to eight distinct models.');
    }
    return selected.map(s => s.model);
  }

  action('sendModels', false, async (page, controller) => {
    const { state, binary, task } = page;
    const { signal } = controller;
    const selected = page.recipient ? [page.recipient] : await recipients(signal);
    if (!selected) return;
    active(page);
    const send = 'Send to ' + selected.length + (selected.length === 1 ? ' Model' : ' Models');
    const attempt = task.retry?.attempt || 1;
    const detail = 'Attempt ' + attempt + ' of ' + models.maxAttempts + '\n' +
      selected.map(m => m.label).join('\n') + '\n\n' + Buffer.byteLength(task.prompt) +
      ' bytes per request, including the full source and comments. Providers may retain this message or charge for the request.';
    if (await window.showWarningMessage('Send the message in this tab?', { modal: true, detail }, send) !== send) return;
    active(page);
    const replies = await progress(controller, 'Qwain · Waiting for model proposals', async () => {
      await models.refresh(state, binary, task, signal);
      active(page);
      page.used = true;
      let blocked;
      const beforePost = async child => {
        try {
          await models.refresh(state, binary, task, child);
          active(page);
        } catch (e) {
          if (!child.aborted) blocked = e;
          throw e;
        }
      };
      const result = await models.collect(state, task, selected, signal, undefined, beforePost);
      if (blocked) throw blocked;
      return result;
    });
    active(page);
    const retained = page.retained || [];
    const rows = [];
    for (const [i, reply] of replies.entries()) {
      const number = page.slot || i + 1;
      const same = reply.fix && retained.find(r => r.fix.replacement === reply.fix.replacement);
      const row = same ? { label: reply.label, supplied: reply.supplied, status: 'Same as #' + same.origin.number } : reply;
      rows.push({ ...row, number, recipient: selected[i], attempt });
    }
    const report = rows.map(({ number, label, fix, supplied, status, unchanged, attempt }) =>
      '#' + number + '  ' + label + '  ·  Attempt ' + attempt + '/' + models.maxAttempts + '\n' +
      (supplied ? '    Model returned ' + JSON.stringify(supplied) + '\n    Removed the extra return keyword.\n' : '') +
      (fix ? '    ' + fix.replacement : '    [' + (unchanged ? 'Unchanged expression' : status) + ']')).join('\n\n');
    const passed = retained.map(({ origin, fix }) =>
      '#' + origin.number + '  ' + origin.label + '  ·  Passed earlier\n    ' + fix.replacement).join('\n\n');
    const next = { state, binary, task, retained };
    forget(page);
    await show(next, 'Target  ' + task.target + '  ·  line ' + task.site.line + '\nOriginal\n    ' +
      task.site.original + '\n\n' + (passed ? passed + '\n\n' : '') + report + '\n\n' +
      (rows.some(r => r.fix) ? 'Choose Check Proposals… to select expressions to run. Qwain has no sandbox.' :
        rows.some(r => r.status === models.invalid) && attempt < models.maxAttempts ?
          'No new code ran. Choose Check Proposals… to prepare a retry.' : 'No new proposal to run.') +
      (passed ? '\nChoose Review Passing Proposals to skip this reply.' : ''), rows);
  });

  async function review(page, checked) {
    const { state, binary, task } = page;
    await models.refresh(state, binary, task, page.controller.signal);
    active(page);
    page.checked = checked;
    if (await present(state, binary, checked) !== false) forget(page);
  }

  action('reviewPassing', undefined, page => review(page, page.checked ?? page.retained));

  async function offerRetry(page, controller, failed, retained) {
    const { state, binary, task } = page;
    if (!failed.length || (task.retry?.attempt || 1) >= models.maxAttempts) return false;
    const options = failed.map(row => ({
      label: 'Retry with feedback · #' + row.number + ' ' + row.label, retry: row,
      detail: row.fix ? 'Run the shared file alone, including integer boundary probes. No sandbox.' :
        'Explain the reply format or unchanged expression. No code will run.'
    }));
    options.unshift({ label: retained.length ? 'Review passing proposals' : 'Stop here' });
    const choice = await window.showQuickPick(options, {
      title: 'Prepare another attempt? Review the new message before sending.'
    });
    active(page);
    if (!choice) {
      // Escape dismisses the picker. Reopen it without executing any code again.
      page.resume = { failed, retained };
      return true;
    }
    page.resume = undefined;
    const row = choice.retry;
    if (!row) return false;
    const { signal } = controller;
    const next = await progress(controller, 'Qwain · Checking the shared file alone', async () => {
      await models.refresh(state, binary, task, signal);
      active(page);
      const result = await models.retryTask(binary, task, row, signal);
      await models.refresh(state, binary, task, signal);
      return result;
    });
    active(page);
    if (!next) {
      void window.showWarningMessage('Qwain · No feedback could be reproduced in the shared file alone. No request prepared.');
      return false;
    }
    page.used = true;
    forget(page);
    await show({ state, binary, task: next, recipient: row.recipient, slot: row.number, retained }, next.prompt);
    return true;
  }

  action('checkModels', true, async (page, controller) => {
    if (page.checked) return review(page, page.checked);
    const { state, binary, task, rows, retained } = page;
    const { signal } = controller;
    if (page.resume) {
      const saved = page.resume;
      if (await offerRetry(page, controller, saved.failed, saved.retained)) return;
      if (saved.retained.length) return review(page, saved.retained);
      return;
    }
    const choices = rows.filter(r => r.fix).map(row => ({
      label: '#' + row.number + '  ' + row.label, detail: row.fix.replacement, row, picked: true
    }));
    const invalid = rows.filter(r => r.status === models.invalid);
    if (!choices.length) {
      if (await offerRetry(page, controller, invalid, retained)) return;
      if (retained.length) return review(page, retained);
      void window.showWarningMessage('Qwain · No proposal to run. No request sent.');
      return;
    }
    const selected = await window.showQuickPick(choices, { canPickMany: true,
      title: 'Run the selected proposals on local copies?', placeHolder: 'Qwain has no sandbox. Only run expressions you trust.' });
    if (!selected?.length) return;
    active(page);
    const { checked, rejected, failed } = await progress(controller, 'Qwain · Checking selected proposals', async () => {
      await models.refresh(state, binary, task, signal);
      active(page);
      const run = (mode, arg) => core.request(binary, state.source, mode, arg, signal, state.index.project);
      const result = await models.check(state, task.line, selected.map(s => s.row), run, signal);
      await models.refresh(state, binary, task, signal);
      return result;
    });
    active(page);
    const passing = [...retained, ...checked];
    if (rejected.length) {
      void window.showWarningMessage('Qwain · ' + passing.length + ' passed. Rejected proposals\n' + rejected.join('\n'));
    }
    if (await offerRetry(page, controller, [...failed, ...invalid], passing)) return;
    if (passing.length) await review(page, passing);
  });

  return async (state, line, run, signal) => {
    const binary = cli();
    const report = await run('repair', { line, sites: true });
    const choices = await models.targets(state, binary, report, line, signal);
    sameEditor({ state, binary });
    const selected = choices.length === 1 ? choices[0] : (await window.showQuickPick(
      choices.map(c => ({ label: c.target + '  ·  L' + c.site.line, detail: c.site.original, choice: c })),
      { title: 'Which expression should the models repair?', placeHolder: 'Review the message before sending.' }))?.choice;
    if (!selected) return;
    sameEditor({ state, binary });
    const task = { ...selected, prompt: models.prompt(selected), report, line };
    await window.showTextDocument(state.doc, { preview: false });
    await show({ state, binary, task }, task.prompt);
  };
}

module.exports = { install };
