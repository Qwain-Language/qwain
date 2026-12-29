#!/usr/bin/env node
'use strict';

// Read-only stdio adapter. Reuse the same snapshot bridge as the VS Code
// extension. A URI identifies a buffer and is never opened as a path.
const core = require('../vscode/src/core.cjs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { stdin, stdout } = process;
const [flag, cli, ...extra] = process.argv.slice(2);
const [projectFlag, dir, entryFlag, entryName] = extra;
if (flag !== '--cli' || !core.validPath(cli) || (extra.length &&
    (projectFlag !== '--project' || !dir || !path.isAbsolute(dir) ||
    !(extra.length === 2 || extra.length === 4 && entryFlag === '--entry' && /^[a-zA-Z0-9_-]+$/.test(entryName))))) {
  console.error('Usage: node server.cjs --cli ABSOLUTE_PATH_TO_QWAIN [--project ABSOLUTE_DIR [--entry NAME]]');
  process.exit(2);
}

const docs = new Map(), pending = new Map();
const session = core.projectSession();
const uriFor = name => pathToFileURL(path.join(dir, name)).href;
let phase = 'start', entry, project, supportsRelated = false;
function send(message) {
  const body = JSON.stringify({ jsonrpc: '2.0', ...message });
  stdout.write('Content-Length: ' + Buffer.byteLength(body) + '\r\n\r\n' + body);
}
const error = (id, code, message) => send({ id, error: { code, message } });
const reply = (id, result) => send({ id, result });
function range(line, start, end) {
  return { start: { line, character: start }, end: { line, character: end } };
}
function publish(doc, messages) {
  const diagnostics = messages.map(message => {
    const problem = core.diagnostic(message);
    const line = Math.max(0, Math.min(problem.line - 1, doc.lines.length - 1));
    const text = doc.lines[line];
    const field = problem.code === 'call.add_required' && doc.addition;
    const related = supportsRelated ? core.relatedLocations(problem, doc.conflict, doc.lines.length) : [];
    const relatedInformation = related.length ? related.map(({ line, message }) => ({
      location: { uri: doc.uri, range: range(line, 0, doc.lines[line].length) }, message
    })) : undefined;
    return { source: 'Qwain', severity: 1, code: problem.code, relatedInformation,
      range: field ? field.range : range(line, ...(core.fieldRange(problem.raw, text) || [text.length - text.trimStart().length, text.length])),
      message: problem.message };
  });
  send({ method: 'textDocument/publishDiagnostics', params: { uri: doc.uri, version: doc.version, diagnostics } });
}

function cancelRename(request) {
  if (request.doc.renaming !== request) return;
  request.doc.renaming = undefined;
  request.controller.abort();
}

function invalidate(uri) {
  const doc = docs.get(uri);
  if (!doc) return;
  docs.delete(uri);
  clearTimeout(doc.timer);
  doc.controller.abort();
  for (const [id, request] of pending) {
    if (request.doc !== doc) continue;
    cancelRename(request);
    pending.delete(id);
    error(id, -32801, 'Document changed');
  }
}
function inspect(doc) {
  clearTimeout(doc.timer);
  doc.analysis ??= (doc.group ? core.inspectProject(cli, doc.group, doc.uri, doc.controller.signal) :
    core.request(cli, doc.text, 'inspect', undefined, doc.controller.signal)).then(index => {
    if (docs.get(doc.uri) !== doc) return;
    doc.addition = core.fieldEdit(doc.text, index.fieldFix);
    publish(doc, index.diagnostics);
    return index;
  }).catch(e => {
    if (docs.get(doc.uri) !== doc) return;
    doc.conflict = e.conflict;
    if (e.core && e.fieldFix) {
      try { doc.addition = core.fieldEdit(doc.text, e.fieldFix); } catch { /* diagnostic only */ }
    }
    publish(doc, [e.core || e.message === 'limit.source' ? e.message : 'ide.unavailable Check the Qwain executable and the ide protocol.']);
  });
  return doc.analysis;
}
// A change to any member retires all pending lookups on that snapshot.
function regroup(delay) {
  project?.controller.abort();
  const members = [...docs.values()].filter(doc => core.projectPath(entry, doc.uri));
  project = dir ? core.diskProject(dir, entryName, uriFor, members) :
    docs.has(entry) ? core.openProject(entry, members) : undefined;
  if (project && members.length) project.session = session;
  else session.dispose();
  for (const old of members) {
    invalidate(old.uri);
    const doc = { uri: old.uri, version: old.version, text: old.text, lines: old.lines,
      controller: new AbortController(), group: project };
    docs.set(doc.uri, doc);
    schedule(doc, delay);
  }
}
function schedule(doc, delay) {
  if (doc.text == null) {
    doc.analysis = Promise.resolve(undefined);
    publish(doc, ['limit.source']);
  } else {
    doc.timer = setTimeout(() => inspect(doc), delay);
  }
}
function update(uri, version, text, delay) {
  if (typeof uri !== 'string' || typeof text !== 'string' || !Number.isSafeInteger(version)) return;
  if (!docs.has(uri) && docs.size >= 32) {
    send({ method: 'window/showMessage', params: { type: 2, message: 'Qwain supports 32 open documents.' } });
    return;
  }
  invalidate(uri);
  const large = Buffer.byteLength(text) > core.maxSource;
  const doc = { uri, version, text: large ? null : text, lines: large ? [''] : text.split(/\r?\n/),
    controller: new AbortController() };
  docs.set(uri, doc);
  if (core.projectPath(entry, uri)) regroup(delay);
  else schedule(doc, delay);
}

function actions(doc, params) {
  const add = doc.addition, at = params.range;
  if (!add || !at?.start || !at.end || params.context?.only && !params.context.only.includes('quickfix')) return [];
  const before = (p, q) => p.line < q.line || p.line === q.line && p.character < q.character;
  if (before(at.end, add.range.start) || before(add.range.end, at.start)) return [];
  return [{ title: add.title, kind: 'quickfix', edit: { documentChanges: [{
    textDocument: { uri: doc.uri, version: doc.version },
    edits: [{ range: add.range, newText: add.fix.replacement }]
  }] } }];
}

const methods = ['hover', 'definition', 'codeAction', 'references', 'prepareRename', 'rename', 'documentSymbol']
  .map(name => 'textDocument/' + name);

async function lookup(request, index, params, method) {
  const { doc } = request;
  if (method === 'textDocument/codeAction') return actions(doc, params);
  if (method === 'textDocument/documentSymbol') {
    return core.symbols(index, doc.text).filter(s => !s.imported).map(s => ({
      name: s.name, kind: s.kind === 'function' ? 12 : s.kind === 'type' ? 23 : 13,
      location: { uri: doc.uri, range: s.uses[0].range }
    }));
  }
  const pos = params.position;
  if (!index || !Number.isInteger(pos?.line) || !Number.isInteger(pos.character)) return null;
  const hit = core.symbolAt(index, doc.text, pos);
  const location = use => ({ uri: use.uri || doc.uri, range: use.range });
  if (method === 'textDocument/definition') return hit ? location(hit.symbol.uses[0]) : null;
  if (method === 'textDocument/references') {
    return hit ? hit.symbol.uses.slice(params.context?.includeDeclaration ? 0 : 1)
      .map(location) : [];
  }
  if (method === 'textDocument/prepareRename') return hit?.canRename ? hit.range : null;
  if (method === 'textDocument/rename') {
    if (!hit?.canRename) return null;
    if (doc.renaming) throw new Error('Another rename is being checked.');
    request.controller = new AbortController();
    doc.renaming = request;
    try {
      const edits = await core.rename(cli, doc.text, index, hit, params.newName, request.controller.signal);
      return { documentChanges: [{ textDocument: { uri: doc.uri, version: doc.version }, edits }] };
    } finally { if (doc.renaming === request) doc.renaming = undefined; }
  }
  const line = doc.lines[pos.line];
  if (!line || pos.character < 0 || pos.character >= line.length) return null;
  if (method === 'textDocument/hover') {
    if (index.origins?.length) {
      const offset = doc.text.split('\n', pos.line).reduce((n, row) => n + row.length + 1, pos.character);
      const origin = core.originAt(index, doc.text, offset);
      if (origin) return { contents: { kind: 'plaintext', value: origin.label }, range: origin.range };
    }
    const info = core.symbolHover(index, hit);
    if (info) return { contents: { kind: 'plaintext', value: info.label }, range: info.range };
  }
  for (const match of line.matchAll(/[A-Za-z_][A-Za-z0-9_]*/g)) {
    const [word] = match, start = match.index, end = start + word.length;
    if (pos.character < start || pos.character >= end) continue;
    const label = core.typeAt(index, pos.line + 1, line, start, word);
    if (!label) return null;
    return { contents: { kind: 'plaintext', value: label }, range: range(pos.line, start, end) };
  }
  return null;
}

function dispose() {
  project?.controller.abort();
  session.dispose();
  for (const uri of docs.keys()) invalidate(uri);
}

function handle(packet) {
  if (packet?.jsonrpc !== '2.0' || typeof packet.method !== 'string') return error(null, -32600, 'Invalid request');
  const { id, method, params } = packet;
  const request = id !== undefined;
  if (method === 'exit' && !request) {
    dispose();
    process.exitCode = phase === 'stopped' ? 0 : 1;
    stdin.destroy();
    return;
  }
  if (phase === 'start' && method === 'initialize' && request) {
    supportsRelated = params?.capabilities?.textDocument?.publishDiagnostics?.relatedInformation === true;
    const root = params?.initializationOptions?.qwainEntry;
    if (root !== undefined && (typeof root !== 'string' || !core.projectPath(root, root))) {
      return error(id, -32602, 'qwainEntry must be a Qwain file URI');
    }
    if (dir && root) return error(id, -32602, 'Choose --project or qwainEntry');
    entry = dir ? uriFor('qwain.toml') : root;
    phase = 'ready';
    return reply(id, { capabilities: {
      textDocumentSync: { openClose: true, change: 1 }, positionEncoding: 'utf-16',
      hoverProvider: true, definitionProvider: true, codeActionProvider: { codeActionKinds: ['quickfix'] },
      referencesProvider: true, documentSymbolProvider: true, renameProvider: { prepareProvider: true }
    }, serverInfo: { name: 'Qwain' } });
  }
  if (phase !== 'ready') {
    if (request) error(id, phase === 'start' ? -32002 : -32600, 'Server is not running');
    return;
  }
  if (method === 'shutdown' && request) {
    phase = 'stopped';
    dispose();
    return reply(id, null);
  }
  const file = params?.textDocument, uri = file?.uri;
  const doc = docs.get(uri);
  if (!request) {
    switch (method) {
      case 'workspace/didChangeWatchedFiles':
        // Client paths are only invalidation hints. Always reload the configured root.
        if (dir) regroup(150);
        break;
      case 'textDocument/didOpen':
        if (file?.languageId === 'qwain') update(uri, file.version, file.text, 0);
        break;
      case 'textDocument/didChange': {
        if (!doc || file.version <= doc.version) break;
        const changes = params.contentChanges;
        if (Array.isArray(changes) && changes.length === 1 && changes[0]?.range == null &&
            typeof changes[0]?.text === 'string') update(uri, file.version, changes[0].text, 180);
        else {
          invalidate(uri);
          publish(doc, ['ide.full_sync The editor must send the complete document.']);
          if (core.projectPath(entry, uri)) regroup(0);
        }
        break;
      }
      case 'textDocument/didClose':
        if (doc) { invalidate(uri); publish(doc, []); }
        if (doc && core.projectPath(entry, uri)) regroup(0);
        break;
      case '$/cancelRequest': {
        const request = pending.get(params?.id);
        if (request) {
          cancelRename(request);
          pending.delete(params.id);
          error(params.id, -32800, 'Request cancelled');
        }
        break;
      }
    }
    return;
  }
  if (!methods.includes(method)) {
    return error(id, -32601, 'Method not supported');
  }
  if (!doc) return reply(id, null);
  const item = { doc };
  pending.set(id, item);
  inspect(doc).then(async index => {
    if (pending.get(id) !== item) return;
    try {
      const result = await lookup(item, index, params, method);
      if (pending.get(id) === item) reply(id, result);
    } catch (e) {
      if (pending.get(id) === item) error(id, -32803, e.message);
    } finally { if (pending.get(id) === item) pending.delete(id); }
  });
}

// Content-Length counts UTF-8 bytes. One read may split a character or
// contain several requests. A bad frame has no reliable resync point.
let buffer = Buffer.alloc(0);
const decoder = new TextDecoder('utf-8', { fatal: true });
function receive(chunk) {
  buffer = Buffer.concat([buffer, chunk]);
  while (buffer.length) {
    const end = buffer.indexOf('\r\n\r\n');
    if (end < 0 && buffer.length <= 8192) return;
    if (end < 0 || end > 8192) throw new Error('Invalid header');
    const headers = buffer.toString('ascii', 0, end).split('\r\n');
    const lengths = headers.filter(h => /^Content-Length:/i.test(h));
    const match = /^Content-Length:\s*(\d+)\s*$/i.exec(lengths[0]);
    if (lengths.length !== 1 || !match || Number(match[1]) > 1048576) throw new Error('Invalid length');
    const next = end + 4 + Number(match[1]);
    if (buffer.length < next) return;
    const body = buffer.subarray(end + 4, next);
    buffer = buffer.subarray(next);
    let packet;
    try { packet = JSON.parse(decoder.decode(body)); }
    catch { error(null, -32700, 'Invalid JSON'); continue; }
    handle(packet);
    if (stdin.destroyed) return;
  }
}
stdin.on('data', chunk => {
  try { receive(chunk); }
  catch {
    process.exitCode = 1;
    stdin.destroy();
    console.error('Invalid Qwain LSP message');
  }
});
stdin.on('close', dispose);
