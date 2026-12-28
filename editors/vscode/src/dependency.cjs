'use strict';
// A saved project and a proposed local library. A static plan comes first.
// Only a person can start evaluation, answer, and choose a new review folder.
const { execFile } = require('node:child_process');
const path = require('node:path');
const core = require('./core.cjs');

const revision = /^[a-f0-9]{64}$/;
const receipt = /^[a-f0-9]{64}\.-?\d{1,19}$/;
const version = /^\d[A-Za-z0-9.+-]{0,63}$/;
const source = /^(?:[A-Za-z0-9_][\w.-]*\/)*[A-Za-z0-9_][\w.-]*$/;
const query = /^(?:[A-Za-z_]\w*\.)*[A-Za-z_]\w*\(\s*-?\d+\s*\.\.=?\s*-?\d+\s*\)$/;
const unsupported = 'Choose a Qwain CLI with dependency comparison support from the same build as this extension.';

function answerError(type, text) {
  if (typeof text !== 'string' || Buffer.byteLength(text) > 4096 ||
      Buffer.from(text).toString('utf8') !== text || /[\u0000-\u0008\u000a-\u001f\u007f-\u009f]/.test(text)) {
    return 'Enter one UTF-8 line of at most 4096 bytes.';
  }
  if (type === 'str') return;
  if (type === 'bool') return /^(true|false)$/.test(text) ? undefined : 'Enter true or false.';
  if (type !== 'int' || !/^[+-]?\d+$/.test(text) || BigInt.asIntN(64, BigInt(text)) !== BigInt(text)) {
    return 'Enter a signed 64-bit integer.';
  }
}

function validQuestion(q) {
  if (!q || !receipt.test(q.ticket) || !['int', 'str', 'bool'].includes(q.type) ||
      !/^(?:[A-Za-z_]\w*\/)*[A-Za-z_]\w*\.qw(?:ain)?$/.test(q.path) || q.path.startsWith('vendor/')) return false;
  const n = typeof q.input === 'object' ? q.input?.$integer : q.input;
  return /^-?\d{1,19}$/.test(n) && !answerError('int', String(n)) && q.ticket.endsWith('.' + n) &&
    /^(?:[A-Za-z_]\w*\.)*[A-Za-z_]\w*\(-?\d+\)$/.test(q.call) && q.call.endsWith('(' + n + ')') &&
    q.call.split('(')[0].split('.').pop() === q.function;
}

function validResult(reply, spec, action) {
  const p = reply.probe;
  if (!p || reply.name !== spec.name || reply.to !== spec.version || reply.source !== spec.source ||
      p.query !== spec.query || p.limit !== 256 || !Number.isSafeInteger(p.checked) || p.checked < 0 || p.checked > p.limit ||
      !Array.isArray(reply.incomplete) || reply.complete !== (reply.incomplete.length === 0) ||
      typeof reply.exported !== 'boolean' || (action.out === undefined && reply.exported)) return false;
  if (p.status === 'incomplete') return !reply.complete && !reply.ok && !action.question && !p.question && !p.decision;
  if (!reply.complete) return false;
  if (!action.revision && !action.question) {
    return p.status === 'ready' && reply.ok && p.checked === 0 && revision.test(p.revision) &&
      reply.tests === null && p.question === null && p.decision === null;
  }
  if (p.checked === 0) return false;
  if (p.status === 'no_difference') return !action.question && reply.ok && p.question === null && p.decision === null;
  const q = p.question;
  if (!validQuestion(q) || q.call.split('(')[0] !== spec.query.split('(')[0]) return false;
  if (!action.question) {
    return p.status === 'question' && !reply.ok && q.ticket.startsWith(action.revision + '.') && p.decision === null;
  }
  const d = p.decision;
  if (p.status !== 'answered' || q.ticket !== action.question.ticket || q.path !== action.question.path ||
      q.type !== action.question.type || !d || typeof d.example !== 'string' || /[\r\n]/.test(d.example) ||
      !d.example.startsWith(q.ticket.split('.')[1] + ' => ')) return false;
  const fits = (side, label) => Number.isSafeInteger(side?.total) && side.total > 0 &&
    side.total === reply.tests?.[label]?.total + 1 &&
    side.passed === side.total - Number(d.selected !== (label === 'before' ? 'installed' : 'candidate'));
  return [null, 'installed', 'candidate'].includes(d.selected) && fits(d.before, 'before') && fits(d.after, 'after') &&
    reply.ok === !!d.selected && reply.exported === !!(action.out && d.selected);
}

// Use an argument array and a single stdin line. No source text, label or
// permission flag from a workspace can replace a control argument.
async function request(cli, dir, spec, action = {}, signal) {
  if (!core.validPath(cli)) throw new Error(core.setup);
  if (!path.isAbsolute(dir)) throw new Error(core.stale);
  const args = ['deps', path.join(dir, 'qwain.toml')];
  let input = '';
  if (spec) {
    if (!/^[A-Za-z_]\w*$/.test(spec.name) || !version.test(spec.version) || !source.test(spec.source) ||
        !/^\w[\w-]{0,127}$/.test(spec.entry) || !query.test(spec.query) || spec.query.length > 512) {
      throw new Error('Check the package name, version, directory and integer range.');
    }
    args.push('preview', spec.name, spec.version, spec.source, '--entry', spec.entry, '--probe', spec.query);
    if (action.question) {
      const q = action.question;
      if (!validQuestion(q) || q.call.split('(')[0] !== spec.query.split('(')[0] ||
          answerError(q.type, action.answer)) throw new Error(core.stale);
      args.push('--answer', q.ticket);
      input = action.answer + '\n';
      if (action.out !== undefined) {
        if (!path.isAbsolute(action.out)) throw new Error(core.stale);
        args.push('--out', action.out);
      }
    } else if (action.revision && revision.test(action.revision)) {
      args.push('--expect', action.revision);
    } else if (Object.keys(action).length === 0) {
      args.push('--plan');
    } else throw new Error(core.stale);
  }
  args.push('--json');
  return new Promise((resolve, reject) => {
    const child = execFile(cli, args, {
      cwd: __dirname, windowsHide: true, shell: false, signal, encoding: 'utf8',
      timeout: 30000, maxBuffer: 4 * 1024 * 1024
    }, (error, stdout) => {
      if (error?.name === 'AbortError') return reject(error);
      if (error?.killed || error?.code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER') {
        return reject(new Error('The review exceeded the editor time or output limit.'));
      }
      let reply;
      try { reply = core.parse(stdout); } catch { return reject(new Error(unsupported)); }
      if (reply?.schema !== (spec ? 'qwain.deps.preview.v1' : 'qwain.deps.v1')) return reject(new Error(unsupported));
      if (typeof reply.error === 'string') {
        const message = /^(Getting started|Usage:)/.test(reply.error) ? unsupported : reply.error;
        return reject(new Error(message));
      }
      // A question or a failing example is a valid, nonzero process result.
      if ((error?.code ?? 0) !== (reply.ok ? 0 : 1)) return reject(new Error(unsupported));
      if (spec && !validResult(reply, spec, action)) return reject(new Error(unsupported));
      resolve(reply);
    });
    child.stdin.on('error', () => {});
    child.stdin.end(input, 'utf8');
  });
}

function describe(plan) {
  const calls = [...new Set(plan.impact.map(row => row.chain[0]).filter(id => !id.startsWith('vendor.')))];
  const changed = plan.changed.map(file => file.path);
  const summary = list => list.slice(0, 5).join(', ') + (list.length > 5 ? ' …' : '');
  return [
    plan.name + ' ' + plan.from + ' → ' + plan.to + ' · ' + plan.source,
    'Entry · ' + plan.entry,
    changed.length ? 'Changed · ' + summary(changed) : 'The declared files have identical contents.',
    calls.length ? 'Possible callers · ' + summary(calls) : 'No caller changes detected.',
    plan.other_entries.length ? 'Other entries left unchecked · ' + summary(plan.other_entries) : '',
    'This runs examples and calls from both versions locally. Continue only if you trust both sources.'
  ].filter(Boolean).join('\n');
}

function stopped(report) {
  const failed = ['before', 'after'].flatMap(side => {
    const s = report.tests?.[side];
    return s && s.passed < s.total ? [side + ' ' + s.passed + '/' + s.total + ' examples passed'] : [];
  });
  const reasons = failed.length ? failed : report.incomplete.map(core.commandError);
  const suffix = report.probe.remaining;
  const next = suffix && query.test(suffix) ? ' Unchecked range · ' + suffix : '';
  return 'Comparison stopped after ' + report.probe.checked + ' pairs. ' + reasons.join(' · ') + next;
}

async function review({ workspace, window, Uri, env }, folder, { cli, entry, progress }) {
  const binary = cli(), root = folder.uri.fsPath, name = entry();
  if (!workspace.isTrusted || folder.uri.scheme !== 'file' || !core.validPath(binary)) throw new Error(core.setup);
  const key = file => process.platform === 'win32' ? file.toLowerCase() : file;
  const files = new Set(['qwain.toml', 'qwain.lock']);
  const check = () => {
    if (!workspace.isTrusted || binary !== cli() || name !== entry() ||
        !workspace.workspaceFolders?.some(f => f.uri.toString() === folder.uri.toString())) throw new Error(core.stale);
    for (const doc of workspace.textDocuments) {
      if (!doc.isDirty || doc.uri.scheme !== 'file') continue;
      const relative = path.relative(root, doc.uri.fsPath).split(path.sep).join('/');
      if (files.has(key(relative))) throw new Error('Save or discard your changes to ' + relative + ' before comparing.');
    }
  };
  check();
  const manifest = await core.request(binary, '', 'workspace', { dir: root, list: true });
  for (const file of [...manifest.modules, ...manifest.entries.map(e => e.path)]) files.add(key(file));
  check();
  const status = await request(binary, root);
  check();
  if (!status.ready) throw new Error(status.hint || 'Check the installed files with qwain deps.');
  if (!status.packages.length) throw new Error('Declare a local package in qwain.toml first.');
  const item = status.packages.length === 1 ? status.packages[0] :
    (await window.showQuickPick(status.packages.map(p => ({ label: p.name, description: p.version, package: p })),
      { title: 'Choose a dependency to review' }))?.package;
  if (!item) return;
  check();
  const chosen = await window.showOpenDialog({ title: 'Choose the proposed ' + item.name + ' folder inside the project',
    defaultUri: folder.uri, canSelectFiles: false, canSelectFolders: true, canSelectMany: false });
  if (!chosen?.length) return;
  const dir = path.relative(root, chosen[0].fsPath).split(path.sep).join('/');
  if (chosen[0].scheme !== 'file' || !source.test(dir)) throw new Error('Choose a local package folder inside the project.');
  for (const f of item.files) files.add(key(dir + '/' + f.path.slice(('vendor/' + item.name + '/').length)));
  check();
  const next = await window.showInputBox({ title: 'Proposed version of ' + item.name, prompt: 'Installed version · ' + item.version,
    placeHolder: '0.3.0', validateInput: s => version.test(s) ? undefined : 'Enter an exact version starting with a digit.' });
  if (next === undefined) return;
  check();
  const range = await window.showInputBox({ title: 'Which call should Qwain compare?',
    prompt: 'Enter a pure caller with a finite integer range. At most 256 pairs will run.',
    placeHolder: 'checkout(0..121)', validateInput: s => query.test(s) && s.length <= 512 ? undefined :
      'Use caller(0..121) or module.caller(-5..=5).' });
  if (range === undefined) return;
  const spec = { name: item.name, source: dir, version: next, entry: name, query: range };
  check();
  const plan = await request(binary, root, spec);
  check();
  if (plan.probe.status !== 'ready') throw new Error(stopped(plan));
  if (plan.from !== item.version || plan.from_source !== item.source ||
      plan.entry !== manifest.entries.find(e => e.name === name)?.path) throw new Error(core.stale);
  // A manifest edit during the dialogs may have introduced another open,
  // unsaved file. Do not review a selection made for a different file list.
  const current = await core.request(binary, '', 'workspace', { dir: root, list: true });
  check();
  if (JSON.stringify(current) !== JSON.stringify(manifest)) throw new Error(core.stale);
  const go = 'Run Comparison';
  if (await window.showWarningMessage('Compare ' + range + '?', { modal: true, detail: describe(plan) }, go) !== go) return;

  const run = async (label, action) => {
    check();
    const controller = new AbortController();
    const result = await progress(controller, label, () => request(binary, root, spec, action, controller.signal));
    check();
    return result;
  };
  const report = await run('Qwain · Comparing both versions', { revision: plan.probe.revision });
  const probe = report.probe;
  if (!report.complete || probe.status === 'incomplete') throw new Error(stopped(report));
  if (probe.status === 'no_difference') {
    void window.showInformationMessage('No difference in ' + probe.checked + ' pairs for ' + range + '. Other inputs were not checked.');
    return;
  }
  if (probe.status !== 'question') throw new Error(core.stale);
  const q = probe.question;
  const answer = await window.showInputBox({ title: q.call + ' => ?',
    prompt: q.path + ' · ' + probe.checked + ' pairs checked. ' + (q.type === 'str' ?
      'Enter the expected text without quotes.' : 'Enter the expected ' + q.type + ' value.'),
    validateInput: value => answerError(q.type, value) });
  if (answer === undefined) return;
  const confirmed = await run('Qwain · Testing your example on both versions', { question: q, answer });
  const d = confirmed.probe.decision;
  const summary = 'Installed ' + d.before.passed + '/' + d.before.total + ' · candidate ' + d.after.passed + '/' + d.after.total;
  if (!d.selected) {
    const copy = 'Copy Example';
    if (await window.showInformationMessage('Neither version passes. ' + summary, copy) === copy) {
      check();
      await env.clipboard.writeText(d.example);
    }
    return;
  }
  const save = 'Save Review Copy…';
  const detail = [d.example, summary, 'The copy includes private project files and the matching library. Your project stays unchanged.'].join('\n');
  if (await window.showInformationMessage('Only the ' + d.selected + ' version passes.', { modal: true, detail }, save) !== save) return;
  check();
  const target = await window.showSaveDialog({ title: 'Name a new private review folder',
    saveLabel: 'Create Review Folder', defaultUri: Uri.joinPath(folder.uri, 'qwain-review') });
  if (!target) return;
  if (target.scheme !== 'file') throw new Error('Choose a new local folder.');
  check();
  // Replaying the same ticket checks every saved byte again. The CLI alone
  // creates the review. Do not interrupt a write by cancelling a progress UI.
  const saved = await request(binary, root, spec, { question: q, answer, out: target.fsPath });
  if (!saved.exported || saved.probe.decision.selected !== d.selected) throw new Error(core.stale);
  const open = 'Open Example';
  if (await window.showInformationMessage('Created a review in ' + target.fsPath, open) === open && workspace.isTrusted) {
    await window.showTextDocument(Uri.joinPath(target, q.path));
  }
}

module.exports = { review, request, answerError };
