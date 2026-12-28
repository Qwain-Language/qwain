'use strict';
const { stale } = require('./core.cjs');
const scalar = /^(?:true|false|0|-?[1-9]\d{0,18})$/;

// Use the original literal spelling for large integers. JSON numbers can lose
// precision. Accept only the one answered row shown to the user.
function gapEdit(source, name, input, answer, reply) {
  const { line, example, insert, status, actual } = reply;
  const values = input.startsWith('(') && input.endsWith(')') ? input.slice(1, -1).split(', ') : [input];
  const row = input + ' => ' + answer;
  if (!values.every(x => scalar.test(x)) || !scalar.test(answer) || typeof actual !== 'string' || !scalar.test(actual) ||
      reply.function !== name || reply.exported !== false || example !== row ||
      status !== (actual === answer ? 'passes' : 'fails') ||
      !Number.isSafeInteger(line) || line < 4 || line > source.split('\n').length ||
      !['\t\t', '        '].some(indent => ['\n', '\r\n'].some(eol => insert === indent + row + eol))) {
    throw new Error(stale);
  }
  return { line, insert };
}

async function findGaps(vscode, state, { run, assertCurrent, cli }) {
  const { window } = vscode;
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
  const binary = cli();
  const project = state.index.project;
  const pinned = project?.pinned?.has(project.path);
  const report = await run('gaps', fn.label);
  const summary = `${report.probes} inputs tried · ${report.skipped} skipped` +
    (report.limited ? ' · Search limit reached' : '');
  const rows = report.questions.map(q => ({
    label: q.example, description: `L${q.line}`, detail: q.reason
  }));
  const custom = { label: 'Enter another input…' };
  const copy = { label: 'Copy a question…' };
  const readOnly = pinned ? 'Pinned module' : report.examples >= 64 ? '64 examples' : '';
  if (readOnly && !rows.length) return window.showInformationMessage(`Qwain · ${readOnly}. No question found within this search.`);
  const options = readOnly ? rows : [...rows, custom, ...(rows.length ? [copy] : [])];
  const row = await window.showQuickPick(options, {
    title: `${fn.label} · ${summary}`,
    placeHolder: readOnly ? `${readOnly}. Choose a question to copy.` : rows.length ? 'Choose an example to answer.' : 'No question found within this search. Try your own input.'
  });
  if (!row) return;
  assertCurrent(state);
  if (readOnly) return vscode.env.clipboard.writeText(row.label);
  if (row === copy) {
    const choice = await window.showQuickPick(rows, { title: 'Copy an unanswered example' });
    if (!choice) return;
    assertCurrent(state);
    return vscode.env.clipboard.writeText(choice.label);
  }
  const input = row === custom ? await window.showInputBox({
    title: fn.label, prompt: 'Enter one input or a comma-separated list of arguments.', placeHolder: '35, false'
  }) : row.label.slice(0, -' => ?'.length);
  if (!input?.trim()) return;
  const values = input.trim().replace(/^\((.*)\)$/, '$1').split(',').map(s => s.trim());
  if (!values.every(x => scalar.test(x))) throw new Error('Use whole numbers, true or false.');
  const args = values.length === 1 ? values[0] : '(' + values.join(', ') + ')';
  assertCurrent(state);
  const raw = await window.showInputBox({
    title: `${fn.label} · ${args} => ?`,
    prompt: 'What result do you expect? Qwain will check it before you decide whether to add the example.',
    validateInput: s => scalar.test(s.trim()) ? undefined : 'Enter a whole number, true or false.'
  });
  if (!raw) return;
  const answer = raw.trim();
  if (cli() !== binary) throw new Error(stale);
  const reply = await run('answer-gap', [fn.label, args, answer]);
  const edit = gapEdit(state.source, fn.label, args, answer, reply);
  const result = reply.status === 'passes' ? 'The current code passes this example.' :
    `The code returns ${reply.actual}. This example will fail. Earlier examples still pass.`;
  const add = 'Add Example';
  const chosen = await window.showInformationMessage(`${fn.label} · ${reply.example}`, {
    modal: true, detail: result + ' Only this row will be inserted. The implementation stays unchanged.'
  }, add);
  if (chosen !== add) return;
  assertCurrent(state);
  const editor = await window.showTextDocument(state.doc, { preview: false });
  await project?.confirmDisk?.(binary, state.controller.signal);
  assertCurrent(state);
  if (cli() !== binary || editor.document !== state.doc) throw new Error(stale);
  const at = state.doc.lineAt(edit.line - 1).range.start;
  if (!await editor.edit(builder => builder.insert(at, edit.insert))) throw new Error(stale);
  const hint = reply.status === 'passes' ? 'Example added.' : 'Example added. Run Qwain: Explain Fixes… to review the failure.';
  window.setStatusBarMessage('Qwain · ' + hint, 8000);
}

module.exports = { findGaps, gapEdit };
