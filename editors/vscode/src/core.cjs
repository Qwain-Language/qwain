'use strict';
const { execFile } = require('node:child_process');
const path = require('node:path');

const maxSource = 65536;
const stale = 'The document changed. Run the command again.';
const setup = 'Choose a trusted Qwain executable with Qwain: Select CLI…';

function validPath(file) {
  return typeof file === 'string' && path.isAbsolute(file) &&
    (process.platform !== 'win32' || /^[a-z]:[\\/].+\.exe$/i.test(file));
}

// Keep Qwain i64 values intact, including on hosts without JSON.parse context.source.
function parse(text) {
  const safe = text.replace(/"(?:\\.|[^"\\])*"|-?\d{16,}/g, token =>
    token.startsWith('"') || Number.isSafeInteger(Number(token)) ? token : `{"$integer":"${token}"}`);
  return JSON.parse(safe);
}

function request(file, source, mode, argument, signal) {
  return new Promise((resolve, reject) => {
    if (!validPath(file)) throw new Error(setup);
    if (Buffer.byteLength(source) > maxSource) throw new Error('limit.source');
    const args = ['ide', mode];
    if (mode === 'call') {
      if (!argument || /[\r\n\0]/.test(argument) || Buffer.byteLength(argument) > 4096) throw new Error('why.query');
      source = argument + '\n' + source;
    } else if (argument !== undefined) {
      if (!Number.isSafeInteger(argument) || argument < 1) throw new Error('example.unknown');
      args.push(String(argument));
    }
    const child = execFile(file, args, {
      cwd: __dirname, windowsHide: true, shell: false, signal, encoding: 'utf8',
      timeout: mode === 'inspect' ? 6000 : 30000, maxBuffer: 4 * 1024 * 1024
    }, (error, stdout) => {
      if (error?.name === 'AbortError') return reject(error);
      if (error?.killed || error?.code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER') {
        return reject(new Error('The Qwain request exceeded the time or output limit.'));
      }
      let reply;
      try { reply = parse(stdout); } catch { /* Older builds may print usage. */ }
      const schema = ['why', 'call'].includes(mode) ? 'qwain.why.graph.v1' : 'qwain.ide.v1';
      if (reply?.schema === 'qwain.ide.v1' && typeof reply.error === 'string') {
        return reject(Object.assign(new Error(reply.error), { core: true, fieldFix: reply.fieldFix }));
      }
      if (error || reply?.schema !== schema) {
        return reject(new Error('Cannot run qwain ide. Check the CLI path and build with Qwain: Select CLI…'));
      }
      resolve(reply);
    });
    // Early CLI exit (including unsupported versions) is reported above.
    child.stdin.on('error', () => {});
    child.stdin.end(source, 'utf8');
  });
}

function snapshot(doc) {
  const version = doc.version, source = doc.getText();
  return { doc, source, version, current: () => !doc.isClosed && version === doc.version &&
    doc.languageId === 'qwain' && source === doc.getText() };
}

function change(source, fix) {
  const bytes = Buffer.from(source);
  const { offset, original, replacement } = fix;
  const start = bytes.subarray(0, offset).toString('utf8').length;
  if (!Number.isSafeInteger(offset) || offset < 0 || !original || typeof replacement !== 'string' ||
      Buffer.byteLength(source.slice(0, start)) !== offset || !source.startsWith(original, start)) {
    throw new Error(stale);
  }
  const end = start + original.length;
  return { start, end, text: source.slice(0, start) + replacement + source.slice(end) };
}

// The CLI speaks UTF-8 bytes. JS, VS Code and the LSP client use UTF-16.
function point(source, offset) {
  const before = source.slice(0, offset);
  return { line: before.split('\n').length - 1, character: before.length - before.lastIndexOf('\n') - 1 };
}

function fieldEdit(source, fix) {
  if (!fix) return;
  const key = /^\+([A-Za-z_]\w*)$/.exec(fix.replacement)?.[1];
  if (!key || ![key, '.' + key, key + ':'].includes(fix.original.replace(/[ \t]/g, ''))) return;
  const { start, end } = change(source, fix);
  const range = { start: point(source, start), end: point(source, end) };
  if (range.start.line !== fix.line - 1 || range.end.line !== range.start.line) return;
  return { fix, range, title: 'Add ' + fix.replacement + ' to this record' };
}

// Convert only the positions Core resolved. One pass keeps a long list of
// references linear even for CRLF buffers containing non-BMP characters.
const locations = new WeakMap();
function symbols(index, source) {
  if (!index?.symbols) return [];
  if (locations.has(index)) return locations.get(index);
  const positions = new Map();
  for (const s of index.symbols) {
    positions.set(s.definition, null);
    for (const [at] of s.refs) positions.set(at, null);
  }
  let line = 0, character = 0, byte = 0, offset = 0;
  for (const c of source) {
    if (positions.has(byte)) positions.set(byte, { start: { line, character }, offset });
    byte += Buffer.byteLength(c);
    offset += c.length;
    if (c === '\n') { line++; character = 0; } else character += c.length;
  }
  const result = [];
  for (const s of index.symbols) {
    const uses = [];
    for (const [at, form] of [[s.definition, 'name'], ...s.refs]) {
      const location = positions.get(at);
      if (!location || !source.startsWith(s.name, location.offset)) break;
      const { start } = location;
      const end = { line: start.line, character: start.character + s.name.length };
      uses.push({ offset: location.offset, form, range: { start, end } });
    }
    if (uses.length === s.refs.length + 1) result.push({ ...s, uses });
  }
  locations.set(index, result);
  return result;
}

function symbolAt(index, source, pos) {
  if (!Number.isInteger(pos?.line) || !Number.isInteger(pos.character)) return;
  for (const symbol of symbols(index, source)) {
    const use = symbol.uses.find(({ range: { start, end } }) =>
      start.line === pos.line && start.character <= pos.character && pos.character < end.character);
    if (use) return { symbol, range: use.range, canRename: symbol.rename && index.fullyTyped && !index.diagnostics.length };
  }
}

async function rename(file, source, index, hit, name, signal) {
  if (!hit?.canRename || typeof name !== 'string' || !/^[a-z_][A-Za-z0-9_]{0,127}$/.test(name) ||
      /^(?:_|let|var|fn|if|else|match|each|in|return|true|false|self|after|before|runtime|result|main|for|and|or|not|split)$/.test(name)) {
    throw new Error('Choose a local Qwain identifier.');
  }
  const s = hit.symbol;
  if (s.name === name) return [];
  if (symbols(index, source).some(other => other.name === name &&
      (s.kind === 'function' || other.owner === s.owner || other.kind === 'function'))) {
    throw new Error('This name is already in scope.');
  }
  const edits = [];
  let cursor = 0, next = '';
  for (const use of s.uses.slice().sort((a, b) => a.offset - b.offset)) {
    let start = use.offset, end = start + s.name.length, newText = name;
    if (source.slice(start, end) !== s.name) throw new Error(stale);
    if (use.form === 'add' || use.form === 'dot') {
      newText = s.name + ': ' + name;
      if (use.form === 'dot') {
        start = source.slice(0, start).trimEnd().length - 1;
        if (source[start] !== '.') throw new Error(stale);
      }
    } else if (use.form === 'colon') {
      newText = s.name + ': ' + name;
      end = source.indexOf(':', end) + 1;
    }
    if (start < cursor || end <= start || /[\r\n]/.test(source.slice(start, end))) throw new Error(stale);
    next += source.slice(cursor, start) + newText;
    cursor = end;
    const range = use.form === 'dot' || use.form === 'colon'
      ? { start: point(source, start), end: point(source, end) } : use.range;
    edits.push({ range, newText });
  }
  next += source.slice(cursor);
  const checked = await request(file, next, 'inspect', undefined, signal);
  const rebound = symbols(checked, next).find(item => item.name === name && item.kind === s.kind && item.owner === s.owner);
  if (!checked.fullyTyped || checked.diagnostics.length || rebound?.uses.length !== edits.length) {
    throw new Error('Cannot verify all uses of this name.');
  }
  return edits;
}

function originAt(index, source, offset) {
  if (!index?.origins?.length || offset < 0 || offset >= source.length) return;
  const cursor = Buffer.byteLength(source.slice(0, offset));
  const hit = index.origins.findLast(s => s.offset <= cursor && cursor < s.end);
  if (!hit) return;
  const bytes = Buffer.from(source);
  const start = bytes.subarray(0, hit.offset).toString().length;
  const end = bytes.subarray(0, hit.end).toString().length;
  if (!source.startsWith('..', start) || end > source.length) return;
  // Comments and quoted values inside a multi-line source have their own meaning.
  const prefix = source.slice(source.lastIndexOf('\n', offset) + 1, offset);
  if (/[#'"]/.test(prefix.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/g, ''))) return;
  const clip = s => s.length <= 160 ? s : s.slice(0, 159) + '…';
  const width = Math.min(32, Math.max(...hit.fields.map(f => f.name.length)));
  const base = clip(hit.base);
  const lines = [clip(hit.target)];
  for (const f of hit.fields.slice(0, 100)) {
    const value = f.kind === 'copied' ? base + '.' + f.name : f.value;
    lines.push('  ' + clip(f.name).padEnd(width) + ' ← ' + clip(value));
  }
  if (hit.fields.length > 100) lines.push('  …');
  return { label: lines.join('\n'), range: { start: point(source, start), end: point(source, end) } };
}

function typeAt(index, line, text, start, word) {
  // Avoid guessing at fields, strings and comments, or resolving shadowed bindings by name.
  const before = text.slice(0, start).replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/g, '');
  if (/[#'"]/.test(before) || before.endsWith('.')) return;
  if (/(?:^|[(,])\s*\+\s*$/.test(before) && /^\s*:/.test(text.slice(start + word.length))) return;
  const fn = index.functions.find(f => f.line === line || f.name === word && /^\s*\(/.test(text.slice(start + word.length)));
  if (fn && (fn.name === word || fn.line === line && fn.name.split('.').pop().replace(/!$/, '') === word)) {
    return fn.name + '(' + fn.params.map(([n, t]) => n + ': ' + t).join(', ') + ') -> ' + fn.result;
  }
  const scope = index.functions.filter(f => f.line <= line).pop();
  if (!scope || scope.line !== line && !/^[ \t]/.test(text)) return;
  const matches = scope.slots.filter(([name]) => name === word);
  if (matches.length > 1) return;
  const field = scope.params.find(([name]) => name === word) || matches[0];
  if (field) return word + ': ' + field[1].replace(/record#(\d+)/g, (label, i) => index.records[i] ?? label);
}

// Keep the full line if there is no unique field token in the diagnostic.
function fieldRange(message, text) {
  const error = /^call\.(field_exists|spread_override|add_required|add_without_spread) ([A-Za-z_]\w*)$/.exec(message);
  if (!error) return;
  const added = error[1] === 'field_exists' || error[1] === 'add_without_spread';
  const code = text.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|#.*/g, s => ' '.repeat(s.length));
  const fields = [...code.matchAll(/(?:^|[(,])\s*([+.]\s*)?([A-Za-z_]\w*)(?=\s*(?:[:,)]|$))/g)]
    .filter(m => m[2] === error[2] && (m[1]?.startsWith('+') ?? false) === added);
  if (fields.length !== 1) return;
  const [field] = fields;
  const end = field.index + field[0].length;
  return [end - field[2].length - (field[1]?.length || 0), end];
}

function explainError(message) {
  const [key, ...details] = message.split(' ');
  const field = details.join(' ');
  switch (key) {
    case 'type.expected': return 'Expected a value of type ' + field + '.';
    case 'typed.missing_field': return 'The record still needs a value for ' + field + '.';
    case 'typed.spread_field': return 'The type of ' + field + ' differs between the two records.';
    case 'name.unknown_field': return 'Unknown field ' + field + '.';
    case 'call.spread_order': return 'Put ..record before the named fields.';
    case 'call.field_exists': return 'The source record already has a field named ' + field + '. +' + field + ' can only add a new field.';
    case 'call.spread_override': return 'Cannot replace ' + field + ' when copying between record types. Update the source first or list the fields explicitly.';
    case 'call.add_required': return 'The source record has no ' + field + ' field. Use +' + field + ' to add it.';
    case 'call.add_without_spread': return 'Use +' + field + ' only after ..record. In a regular constructor, use ' + field + ': value.';
    case 'call.duplicate_argument': return 'The argument ' + field + ' appears twice.';
    case 'syntax.colon': return 'Add a colon at the end of the header.';
    case 'syntax.bracket': return 'Check the opening and closing brackets.';
    case 'syntax.string': return 'Close the string on this line.';
    case 'limit.source': return 'This file exceeds the 64 KiB limit for Qwain analysis.';
    default: return message;
  }
}

module.exports = { request, snapshot, change, typeAt, validPath, stale, setup, maxSource, parse, explainError, fieldRange,
  fieldEdit, originAt, point, symbols, symbolAt, rename };
