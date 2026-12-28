'use strict';
// Saved reviews are suggestions. Only files already in this editor snapshot
// can be targets. Core must replay the expression before it can be applied.
const fs = require('node:fs/promises');
const path = require('node:path');
const core = require('./core.cjs');
const { value } = require('./why.cjs');

function snapshot(state, edit) {
  const project = state.index?.project;
  if (!project) return [{ path: '', source: edit?.text ?? state.source }];
  const files = [];
  for (const [uri, member] of project.members) {
    const change = edit?.uri === uri ? edit : edit?.caller;
    const item = { path: member.path, source: change?.uri === uri ? change.text : member.text };
    if (uri === project.entry) files.unshift(item);
    else files.push(item);
  }
  return files;
}

function match(state, files) {
  const current = snapshot(state);
  if (!Array.isArray(files) || current.length !== files.length || files[0]?.path !== current[0].path) {
    throw new Error(core.stale);
  }
  const remaining = new Map(current.map(f => [f.path, f.source]));
  for (const file of files) {
    if (typeof file?.source !== 'string' || remaining.get(file.path) !== file.source ||
        !remaining.delete(file.path)) throw new Error(core.stale);
  }
}

function resolve(state, fix) {
  const project = state.index?.project;
  if (project?.pinned?.has(fix.path)) throw new Error('Use qwain deps preview to change a pinned module.');
  const member = project ? [...project.members.values()].find(m => m.path === fix.path) :
    fix.path === '' && { uri: state.doc.uri.toString(), text: state.source };
  if (!member || typeof fix.target !== 'string' || !/^e[1-9]\d{0,6}$/.test(fix.target) ||
      typeof fix.original !== 'string' || /[\r\n\0]/.test(fix.original)) throw new Error(core.stale);
  if (typeof fix.replacement !== 'string' || !fix.replacement.trim() ||
      /[\x00-\x08\x0a-\x1f\x7f\u0085\u2028\u2029\u202a-\u202e\u2066-\u2069]/.test(fix.replacement) ||
      Buffer.byteLength(fix.replacement) > 4096 || Buffer.from(fix.replacement).toString() !== fix.replacement) {
    throw new Error('edit.invalid_expression');
  }
  const edit = core.change(member.text, fix);
  if (core.point(member.text, edit.start).line + 1 !== fix.line) throw new Error(core.stale);
  return { ...edit, uri: member.uri, path: fix.path, before: member.text };
}

function validateReport(state, report, line) {
  if (report?.schema !== 'qwain.repair.v1' || report.path !== (state.index?.project?.path || '') ||
      !Number.isSafeInteger(line) || line < 1 || report.failure?.line !== line ||
      !Array.isArray(report.sites) || report.sites.length > 64 ||
      !Number.isSafeInteger(report.total) || report.total < 1 || report.total > 256) throw new Error(core.stale);
  if (report.sites.some(s => !s || typeof s.original !== 'string' || typeof s.path !== 'string' ||
      typeof s.target !== 'string')) throw new Error(core.stale);
}

function candidates(state, report, line, allowSites = false) {
  validateReport(state, report, line);
  const options = report.sites.filter(site => site.replacement !== undefined);
  if (allowSites && !options.length && report.status === 'inspected') return [];
  if (report.status !== (options.length ? 'verified' : 'no_match')) throw new Error(core.stale);
  const editable = options.filter(fix => !state.index?.project?.pinned?.has(fix.path));
  for (const fix of editable) resolve(state, fix);
  return editable;
}

// A model supplies just an address and an expression. All source ranges
// come from the selected local snapshot, including the module qualifier.
function proposal(state, sites, text) {
  const format = 'Paste one JSON object with only "target" and "replace".';
  if (typeof text !== 'string' || Buffer.byteLength(text) > 32 * 1024) throw new Error(format);
  let answer;
  try { answer = JSON.parse(text); } catch { throw new Error(format); }
  if (typeof answer?.target !== 'string' || typeof answer.replace !== 'string' ||
      Object.keys(answer).length !== 2) throw new Error(format);
  const found = sites.filter(s => (s.path ? s.path + ':' : '') + s.target === answer.target);
  if (found.length !== 1) throw new Error('repair.outside_slice');
  const fix = { ...found[0], replacement: answer.replace };
  resolve(state, fix);
  return fix;
}

// Keep untrusted code and sample values out of the QuickPick icon syntax.
function plain(text) {
  return text.replace(/[\x00-\x1f\x7f\u0085\u2028-\u202e\u2066-\u2069]/g, ' ').replaceAll('$(', '\\$(');
}

function observation(row) {
  const args = row.inputs ? row.inputs.map(value).join(', ') : '…';
  const where = (row.path ? row.path + ':' : 'L') + row.line;
  const field = row.field ? ' after.' + row.field : '';
  return where + ' ' + row.function + '(' + args + ')' + field + '  ' +
    value(row.before) + ' → ' + value(row.after) + ' (expected ' + value(row.expected) + ')';
}

// Rows are explanatory only. The caller must replay the chosen expression
// against the current editor snapshot before showing an applicable diff.
function explanations(state, report, line) {
  validateReport(state, report, line);
  if (report.status !== 'explained' || !Array.isArray(report.trials) ||
      report.trials.length !== report.probes || report.probes > 24 ||
      report.sites.some(s => s.replacement !== undefined)) throw new Error(core.stale);
  const rows = report.trials.map(t => {
    const found = report.sites.filter(s => s.path === t.path && s.target === t.target);
    if (found.length !== 1 || typeof t.replacement !== 'string') throw new Error(core.stale);
    const [site] = found;
    const prefix = (site.path ? site.path + ':' : 'L') + site.line + ' · ' + site.target;
    const label = plain(site.original + ' → ' + t.replacement);
    if (t.status === 'error' && typeof t.error === 'string') {
      return { label, description: prefix + ' · Error', detail: plain(core.commandError(t.error)) };
    }
    const passed = t.status === 'verified';
    if (!['verified', 'rejected'].includes(t.status) || !t.selected || t.selected.path !== report.path ||
        t.selected.line !== line || ![t.fixed, t.regressed, t.remaining].every(n => Number.isSafeInteger(n) && n >= 0) ||
        t.fixed + t.remaining !== report.failures || t.regressed > report.total - report.failures ||
        !!t.regression !== (t.regressed > 0) || passed !== (!t.regressed && !t.remaining && t.selected.passed === true)) {
      throw new Error(core.stale);
    }
    const result = passed ? report.total + '/' + report.total + ' passed' :
      t.fixed + ' fixed · ' + t.regressed + ' regressed · ' + t.remaining + ' still failing';
    const evidence = [observation(t.selected)];
    if (t.regression) evidence.push('Regression ' + observation(t.regression));
    if (t.unresolved) evidence.push('Still failing ' + observation(t.unresolved));
    const pinned = state.index?.project?.pinned?.has(site.path);
    if (pinned) evidence.push('Use qwain deps preview for a pinned module.');
    const row = { label, description: prefix + ' · ' + result, detail: plain(evidence.join(' · ')) };
    if (passed && !pinned) {
      row.fix = { ...site, replacement: t.replacement };
      resolve(state, row.fix);
    }
    return row;
  });
  return rows.sort((a, b) => Number(!!b.fix) - Number(!!a.fix));
}

async function read(file, limit) {
  const meta = await fs.lstat(file);
  if (!meta.isFile() || meta.size > limit) throw new Error(core.stale);
  const handle = await fs.open(file, 'r');
  try {
    const data = Buffer.alloc(meta.size + 1);
    let size = 0;
    while (size < data.length) {
      const { bytesRead } = await handle.read(data, size, data.length - size);
      if (!bytesRead) break;
      size += bytesRead;
    }
    if (size !== meta.size) throw new Error(core.stale);
    return new TextDecoder('utf-8', { fatal: true }).decode(data.subarray(0, size));
  } finally { await handle.close(); }
}

async function saved(state, file) {
  if (typeof file !== 'string' || !path.isAbsolute(file) || path.basename(file) !== 'review.json') {
    throw new Error('Choose review.json from a local Qwain repair directory.');
  }
  const dir = path.dirname(file);
  if (!(await fs.lstat(dir)).isDirectory()) throw new Error(core.stale);
  const report = core.parse(await read(file, 1024 * 1024));
  const line = report.failure?.line;
  const fixes = candidates(state, report, line, true);
  // Only fixed siblings of the selected file. Ignore any candidate source or
  // paths the report might supply, even when the report claims a passing run.
  const saved = JSON.parse(await read(path.join(dir, 'snapshot.json'), 16 * 1024 * 1024));
  if (saved.schema !== 'qwain.repair.snapshot.v1' || saved.path !== report.path || saved.line !== line) {
    throw new Error(core.stale);
  }
  match(state, saved.files);
  const sites = report.sites.map(s =>
    (s.path ? s.path + ':' : '') + s.target + ' ' + s.offset + ' ' + Buffer.byteLength(s.original)).join(',');
  if (sites !== await read(path.join(dir, 'sites.txt'), 4 * core.maxSource)) throw new Error(core.stale);
  if (!report.sites.length) throw new Error('No editable expression contributed to this failure.');
  return { line, fixes, sites: report.sites };
}

// Both files in a saved review can agree on the wrong address. Check the
// preview range against the unmodified program before running a replacement.
async function replaySaved(state, line, chosen, run) {
  const report = await run('repair', { line, sites: true });
  candidates(state, report, line, true);
  const matches = report.sites.filter(s => s.path === chosen.path && s.target === chosen.target);
  if (report.status !== 'inspected' || matches.length !== 1 ||
      !['offset', 'line', 'original'].every(k => matches[0][k] === chosen[k])) throw new Error(core.stale);
  return replay(state, line, chosen, run);
}

async function replay(state, line, chosen, run) {
  const { path, target, replacement } = chosen;
  const report = await run('repair', { line, path, target, replacement });
  const fixes = candidates(state, report, line);
  if (fixes.length !== 1 || !['path', 'target', 'offset', 'line', 'original', 'replacement']
    .every(k => fixes[0][k] === chosen[k])) throw new Error(core.stale);
  return { fix: fixes[0], report };
}

// Only use a fresh Core response. A smaller path by itself says nothing
// about whether the edit generalizes to another example.
function traceHint(fix) {
  const trace = fix.trace;
  if (trace === null) return 'The edited trace exceeded the recording limit. Qwain could not compare result paths.';
  const swap = typeof trace?.missing_swap === 'string' && /^\(-?\d{1,19}, -?\d{1,19}\) => \?$/.test(trace.missing_swap)
    ? 'Check the other argument order: ' + trace.missing_swap : undefined;
  if (!trace?.removed_inputs?.length) return swap;
  const shown = trace.removed_inputs.slice(0, 3).join(', ').slice(0, 100);
  const more = trace.removed_inputs.length > 3 || shown.length === 100 ? '…' : '';
  return `On this example the result path no longer includes ${shown}${more} ` +
    `(${trace.before_events} → ${trace.after_events} events). ` + (swap || 'Try another input before accepting.');
}

// Neither side is reconstructed from a saved candidate.qw. Both reports have
// already passed repair on the same live document and failing example.
function pair(state, first, second) {
  const line = first.report.failure.line;
  for (const { report, fix } of [first, second]) {
    if (report.total !== first.report.total ||
        !candidates(state, report, line).includes(fix)) throw new Error(core.stale);
  }
  const left = resolve(state, first.fix), right = resolve(state, second.fix);
  if (left.uri === right.uri && left.text === right.text) throw new Error('Choose a different second fix.');
  const project = state.index?.project;
  const pair = { left, right, first, second };
  if (project) {
    const uri = state.doc.uri.toString();
    const member = project.members.get(uri);
    if (!member || member.path !== project.path || member.text !== state.source) throw new Error(core.stale);
    pair.caller = { uri, path: member.path, before: member.text, text: member.text };
    pair.proposals = { line, fixes: [first.fix, second.fix] };
  }
  return pair;
}

// Headings belong only to the read-only preview. Never parse this text back
// into a workspace edit. Two candidates may change different modules.
function previewFiles(first, second, comparing) {
  const file = (edit, text) => '# ' + edit.path + '\n' + text;
  if (!second || first.uri === second.uri) {
    return { before: comparing ? first.text : first.before, text: second?.text ?? first.text };
  }
  return {
    before: file(first, comparing ? first.text : first.before) + '\n\n' + file(second, second.before),
    text: file(first, comparing ? first.before : first.text) + '\n\n' + file(second, second.text)
  };
}

function answerLiteral(text) {
  const value = text.trim();
  return /^(true|false)$/.test(value) ? value : BigInt(value).toString();
}

function answerError(text) {
  if (typeof text === 'string' && /^(true|false)$/.test(text.trim())) return;
  if (typeof text !== 'string' || !/^[+-]?\d{1,19}$/.test(text.trim())) return 'Enter true, false or a signed 64-bit integer.';
  const n = BigInt(text.trim());
  if (BigInt.asIntN(64, n) !== n) return 'Enter true, false or a signed 64-bit integer.';
}

async function ask(pair, name, request) {
  const { left, right } = pair;
  const q = await request(left.text, 'distinguish', { name, right: right.text, ...pair.proposals });
  if (q.function !== name || q.scope !== 'example' || typeof q.example !== 'string' ||
      q.example.split('?').length !== 2) throw new Error(core.stale);
  return { ...pair, name, example: q.example };
}

function questionText({ name, example }) {
  if (example.includes('\n')) return name + ' · ' + example.replace(/\n\t+/g, '  ');
  const args = example.split(' => ')[0];
  return name + (args.startsWith('(') ? args : '(' + args + ')') + ' => ?';
}

// Convert the extra examples in the checked source to one insertion
// in the original document. The expression can be before or after it.
function withExample(edit, text, example) {
  if (typeof text !== 'string' || Buffer.byteLength(text) > core.maxSource ||
      text.length <= edit.text.length) throw new Error(core.stale);
  let i = 0;
  while (i < edit.text.length && edit.text[i] === text[i]) i++;
  const at = text.lastIndexOf('\n', i - 1) + 1;
  const value = text.slice(at, at + text.length - edit.text.length);
  const unit = value.startsWith('\t') ? '\t' : '    ';
  const eol = value.endsWith('\r\n') ? '\r\n' : '\n';
  const expected = example.split('\n').map(s => unit + unit + s.replaceAll('\t', unit) + eol).join('');
  if (value !== expected || edit.text.slice(at) !== text.slice(at + value.length)) throw new Error(core.stale);
  let offset = at;
  if (edit.start !== undefined && at >= edit.start) {
    offset -= edit.text.length - edit.before.length;
    if (offset < edit.end) throw new Error(core.stale);
  }
  return { ...edit, text, insert: { at: offset, value } };
}

async function decide(question, text, request) {
  const error = answerError(text);
  if (error) throw new Error(error);
  const { name, example, left, right, first, second } = question;
  const answer = answerLiteral(text);
  const decision = await request(left.text, 'confirm', { name, example, answer, right: right.text, ...question.proposals });
  if (decision.example !== example.replace('?', answer)) throw new Error(core.stale);
  if (decision.selected === null && decision.source === null && decision.total === 0) {
    return { example: decision.example };
  }
  if (!['left', 'right'].includes(decision.selected) ||
      decision.total !== first.report.total + 1) throw new Error(core.stale);
  const selected = decision.selected === 'left' ? first : second;
  const chosen = question[decision.selected];
  return winner(selected, chosen, question.caller, decision.source, decision.example, decision.total);
}

function winner({ fix, origin }, chosen, caller, source, example, total) {
  const edit = caller && caller.uri !== chosen.uri ?
    { ...chosen, caller: withExample(caller, source, example) } :
    withExample(chosen, source, example);
  return { fix, edit, example, total, origin };
}

function group(state, checked, name) {
  if (checked.length < 2 || checked.length > core.maxRepairs) throw new Error('behavior.group_size');
  const { left, right, caller } = pair(state, checked[0], checked[1]);
  const edits = [left, right];
  const { total, failure: { line } } = checked[0].report;
  for (const { fix, report } of checked.slice(2)) {
    if (report.total !== total || !candidates(state, report, line).includes(fix)) throw new Error(core.stale);
    const edit = resolve(state, fix);
    if (edits.some(e => e.uri === edit.uri && e.text === edit.text)) throw new Error('behavior.duplicate_repair');
    edits.push(edit);
  }
  return { name, checked, edits, caller, line, total, answers: [], remaining: checked.map((_, i) => i) };
}

// Keep identifiers stable as the set shrinks. The view is never an edit.
function comparisons({ remaining, checked, examples }) {
  const view = field => [
    ...examples.map(example => '# Confirmed · ' + example.replace(/\n\t+/g, '  ')),
    ...remaining.map(i => {
      const { fix, origin } = checked[i];
      const heading = origin ? 'Proposal ' + origin.number : 'Fix ' + (i + 1);
      return `# ${heading} · ${fix.path || fix.function} L${fix.line} · ${fix.target}\n${fix[field]}`;
    })
  ].join('\n\n');
  return { before: view('original'), text: view('replacement') };
}

async function narrow(state, round, text, request) {
  const { name, checked, edits, caller, line, remaining: previous } = round;
  const answers = [...round.answers];
  if (text !== undefined) {
    const error = answerError(text);
    if (error) throw new Error(error);
    if (!round.example) throw new Error(core.stale);
    answers.push({ example: round.example, answer: answerLiteral(text) });
  } else if (answers.length) throw new Error(core.stale);
  const fixes = checked.map(c => c.fix);
  const result = await request(state.source, 'narrow', { name, line, fixes, answers });
  const { remaining, question, examples, total, source } = result;
  if (result.function !== name || total !== round.total + answers.length ||
      !Array.isArray(remaining) || remaining.some((i, j) =>
        !previous.includes(i) || j > 0 && i <= remaining[j - 1]) ||
      (answers.length ? remaining.length >= previous.length : remaining.length !== previous.length) ||
      !Array.isArray(examples) || examples.length !== answers.length ||
      answers.some(({ example, answer }, i) => examples[i] !== example.replace('?', answer))) {
    throw new Error(core.stale);
  }
  if (remaining.length === 1) {
    if (question !== null) throw new Error(core.stale);
    const i = remaining[0];
    return winner(checked[i], edits[i], caller, source, examples.join('\n'), total);
  }
  if (source !== null || question !== null && (!remaining.length || typeof question !== 'string' ||
      question.split('?').length !== 2 || answers.some(a => a.example === question))) throw new Error(core.stale);
  return { ...round, remaining, answers, examples, example: question };
}

module.exports = { snapshot, match, resolve, candidates, explanations, proposal, saved, replay, replaySaved, traceHint,
  pair, previewFiles, ask, questionText, answerError, decide, group, comparisons, narrow };
