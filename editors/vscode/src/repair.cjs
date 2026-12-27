'use strict';
// Saved reviews are suggestions. Only files already in this editor snapshot
// can be targets. Core replays the chosen expression before the diff opens.
const fs = require('node:fs/promises');
const path = require('node:path');
const core = require('./core.cjs');

function snapshot(state, edit) {
  const project = state.index?.project;
  if (!project) return [{ path: '', source: edit?.text ?? state.source }];
  const files = [];
  for (const [uri, member] of project.members) {
    const item = { path: member.path, source: edit?.uri === uri ? edit.text : member.text };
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
  const member = project ? [...project.members.values()].find(m => m.path === fix.path) :
    fix.path === '' && { uri: state.doc.uri.toString(), text: state.source };
  if (!member || typeof fix.target !== 'string' || !/^e[1-9]\d{0,6}$/.test(fix.target) ||
      typeof fix.replacement !== 'string' || !fix.replacement || /[\r\n\0]/.test(fix.replacement) ||
      Buffer.byteLength(fix.replacement) > 4096 || /[\r\n\0]/.test(fix.original)) throw new Error(core.stale);
  const edit = core.change(member.text, fix);
  if (core.point(member.text, edit.start).line + 1 !== fix.line) throw new Error(core.stale);
  return { ...edit, uri: member.uri, before: member.text };
}

function candidates(state, report, line) {
  if (report?.schema !== 'qwain.repair.v1' || report.path !== (state.index?.project?.path || '') ||
      !Number.isSafeInteger(line) || line < 1 || report.failure?.line !== line ||
      !Array.isArray(report.sites) || report.sites.length > 64 ||
      !Number.isSafeInteger(report.total) || report.total < 1 || report.total > 256) throw new Error(core.stale);
  const options = report.sites.filter(site => site.replacement !== undefined);
  if (report.status !== (options.length ? 'verified' : 'no_match')) throw new Error(core.stale);
  for (const fix of options) resolve(state, fix);
  return options;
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
  const report = core.parse(await read(file, 1024 * 1024));
  const line = report.failure?.line;
  if (report.schema === 'qwain.repair.v1' && report.status === 'inspected') {
    throw new Error('This review lists possible targets. Run qwain repair with --replace to check an expression.');
  }
  const fixes = candidates(state, report, line);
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
  if (!fixes.length) throw new Error('This review has no proposed expression. Run qwain repair with --replace.');
  return { line, fixes };
}

async function replay(state, line, chosen, run) {
  const { path, target, replacement } = chosen;
  const report = await run('repair', { line, path, target, replacement });
  const fixes = candidates(state, report, line);
  if (fixes.length !== 1 || !['path', 'target', 'offset', 'line', 'original', 'replacement']
    .every(k => fixes[0][k] === chosen[k])) throw new Error(core.stale);
  return { fix: fixes[0], report };
}

module.exports = { snapshot, match, resolve, candidates, saved, replay };
