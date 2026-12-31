'use strict';
const { execFile, spawn } = require('node:child_process');
const path = require('node:path');

const maxSource = 65536;
const stale = 'The document changed. Run the command again.';
const setup = 'Choose a trusted Qwain executable with Qwain: Select CLI…';

// Offer the installer location only. Neither the workspace nor PATH picks a CLI.
function installedPath(platform = process.platform, env = process.env) {
  if (platform === 'win32' && /^[a-z]:[\\/]/i.test(env.LOCALAPPDATA || '')) {
    return path.win32.join(env.LOCALAPPDATA, 'Qwain', 'bin', 'qwain.exe');
  }
  if (platform === 'linux' && path.posix.isAbsolute(env.HOME || '')) {
    return path.posix.join(env.HOME, '.local', 'bin', 'qwain');
  }
}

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

function proposalAddress(project, path, target, replacement) {
  if (typeof target !== 'string' || !/^e[1-9]\d{0,6}$/.test(target) ||
      (project ? ![...project.members.values()].some(m => m.path === path) : path !== '')) {
    throw new Error('repair.outside_slice');
  }
  if (typeof replacement !== 'string' || !replacement || /[\r\n\0]/.test(replacement) ||
      Buffer.byteLength(replacement) > 4096 || Buffer.from(replacement).toString('utf8') !== replacement) {
    throw new Error('edit.invalid_expression');
  }
  return path ? path + ':' + target : target;
}

const maxRepairs = 8;
function comparisonFrame(mode, left, { right, name, answer, example, fixes, answers } = {}, project) {
  const valid = s => typeof s === 'string' && s.length && Buffer.byteLength(s) <= maxSource &&
    Buffer.from(s).toString('utf8') === s;
  if (!valid(name) || /[\r\n\0]/.test(name) || Buffer.byteLength(name) > 4096) throw new Error(stale);
  const confirm = mode === 'confirm';
  if (confirm && (!valid(example) || typeof answer !== 'string' || !/^(?:true|false|-?\d{1,20})$/.test(answer))) {
    throw new Error('behavior.expected_integer');
  }
  if (project || mode === 'narrow') {
    if (!Array.isArray(fixes) || fixes.length < 2 || fixes.length > (mode === 'narrow' ? maxRepairs : 2)) {
      throw new Error(stale);
    }
    const proposals = fixes.map(({ path, target, replacement }) =>
      proposalAddress(project, path, target, replacement) + ' ' + replacement + '\n').join('');
    if (mode === 'narrow') {
      if (!Array.isArray(answers) || answers.length >= fixes.length) throw new Error(stale);
      const history = answers.map(({ example, answer }) => {
        if (!valid(example) || typeof answer !== 'string' || !/^(?:true|false|-?\d{1,19})$/.test(answer)) throw new Error(stale);
        return answer + ' ' + Buffer.byteLength(example) + '\n' + example;
      }).join('');
      return name + '\n' + fixes.length + ' ' + answers.length + '\n' + proposals + history + left;
    }
    const shown = confirm ? answer + ' ' + Buffer.byteLength(example) + '\n' + example : '';
    return name + '\n' + proposals + shown + left;
  }
  if (!valid(left) || !valid(right)) throw new Error('limit.source');
  const header = `${name}\n${Buffer.byteLength(left)} ${Buffer.byteLength(right)}\n`;
  return confirm ? header + answer + '\n' + left + right + example : header + left + right;
}

function request(file, source, mode, argument, signal, project) {
  return new Promise((resolve, reject) => {
    if (!validPath(file)) throw new Error(setup);
    if (!project && Buffer.byteLength(source) > maxSource) throw new Error('limit.source');
    const agent = mode === 'agent';
    const disk = mode === 'workspace' || agent;
    const args = disk ? ['project'] : ['ide'];
    if (disk) {
      if (!path.isAbsolute(argument.dir)) throw new Error('Choose an absolute project folder.');
      args.push(path.join(argument.dir, 'qwain.toml'));
      if (agent) args.push('--agent');
      else {
        if (argument.name) args.push('--entry', argument.name);
        args.push(argument.list ? '--list' : '--sources', '--json');
      }
    } else if (project) {
      args.push('project');
      source = frame(project);
      if (mode === 'impact') {
        args.push('--impact', argument.id);
        if (argument.param) args.push('--default', argument.param);
      } else if (mode !== 'inspect') {
        if (!['test', 'why', 'call', 'views', 'compare', 'gaps', 'answer-gap', 'repair', 'verify', 'distinguish', 'confirm', 'narrow'].includes(mode)) {
          throw new Error('Use single-file mode for this command.');
        }
        args.push(mode);
        if (mode !== 'verify') args.push(project.path);
      }
    } else args.push(mode);
    if (['answer-gap', 'repair', 'verify', 'distinguish', 'confirm', 'narrow'].includes(mode) && Buffer.from(source).toString('utf8') !== source) {
      throw new Error('The buffer contains invalid Unicode. Repair it before continuing.');
    }
    if (['distinguish', 'confirm', 'narrow'].includes(mode)) {
      if (project || mode === 'narrow') {
        if (!Number.isSafeInteger(argument?.line) || argument.line < 1) throw new Error('example.unknown');
        args.push(String(argument.line));
      }
      source = comparisonFrame(mode, source, argument, project);
    } else if (mode === 'repair') {
      const { line, sites, explain, target, replacement, path = '' } = argument || {};
      if (!Number.isSafeInteger(line) || line < 1) throw new Error('example.unknown');
      args.push(String(line));
      if (explain) {
        if (sites || path || target !== undefined || replacement !== undefined) throw new Error('repair.outside_slice');
        args.push('--explain');
        if (explain !== true) {
          if (project || explain.path !== undefined) throw new Error('repair.outside_slice');
          args.push('--replace', proposalAddress(undefined, '', explain.target, explain.replacement));
          source = explain.replacement + '\n' + source;
        }
      } else if (target !== undefined || replacement !== undefined) {
        if (sites) throw new Error('repair.outside_slice');
        args.push('--replace', proposalAddress(project, path, target, replacement));
        source = replacement + '\n' + source;
      } else if (sites) args.push('--sites');
    } else if (['call', 'views', 'compare', 'gaps', 'answer-gap'].includes(mode)) {
      const count = mode === 'answer-gap' ? 3 : mode === 'compare' ? 2 : 1;
      const queries = count > 1 ? argument : [argument];
      if (!Array.isArray(queries) || queries.length !== count) throw new Error('why.query');
      for (const q of queries) {
        if (typeof q !== 'string' || !q || /[\r\n\0]/.test(q) || Buffer.byteLength(q) > 4096) throw new Error('why.query');
      }
      source = queries.join('\n') + '\n' + source;
    } else if (!disk && mode !== 'impact' && argument !== undefined) {
      if (!Number.isSafeInteger(argument) || argument < 1) throw new Error('example.unknown');
      args.push(String(argument));
    }
    // A comparison contains two complete recordings. Keep single-file
    // responses and persistent project sessions at their existing limits.
    const replyMiB = disk ? 16 : mode === 'compare' ? 8 : 4;
    const seconds = ['inspect', 'impact', 'workspace'].includes(mode) ? 6 : 30;
    const child = execFile(file, args, {
      cwd: __dirname, windowsHide: true, shell: false, signal, encoding: 'utf8',
      timeout: seconds * 1000, maxBuffer: replyMiB * 1024 * 1024
    }, (error, stdout) => {
      if (error?.name === 'AbortError') return reject(error);
      if (error?.code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER') {
        const hint = ['views', 'compare'].includes(mode) ? ' Try a smaller input or inspect a helper function.' : '';
        return reject(new Error('The Qwain reply exceeded the ' + replyMiB + ' MiB editor limit.' + hint));
      }
      if (error?.killed) return reject(new Error('The Qwain request timed out after ' + seconds + ' seconds.'));
      let reply;
      try { reply = disk ? JSON.parse(stdout) : parse(stdout); } catch { /* Older builds may print usage. */ }
      const schema = agent ? 'qwain.agent.v1' : disk ? (argument.list ? 'qwain.manifest.v1' : 'qwain.workspace.v1') :
        project && ['inspect', 'impact'].includes(mode) ? 'qwain.project.v1' :
        project && mode === 'verify' ? 'qwain.project.tests.v1' :
        mode === 'distinguish' ? 'qwain.behavior-question.v1' :
        mode === 'confirm' ? 'qwain.ide.decision.v1' :
        mode === 'narrow' ? 'qwain.ide.selection.v1' :
        mode === 'repair' ? 'qwain.repair.v1' :
        mode === 'answer-gap' ? 'qwain.requirement.v1' :
        mode === 'gaps' ? 'qwain.gaps.v1' :
        mode === 'views' ? 'qwain.why.views.v1' :
        mode === 'compare' ? 'qwain.why.views.compare.v1' :
        ['why', 'call'].includes(mode) ? 'qwain.why.graph.v1' : 'qwain.ide.v1';
      if (['qwain.ide.v1', 'qwain.project.v1'].includes(reply?.schema) && typeof reply.error === 'string') {
        if (['distinguish', 'confirm', 'narrow'].includes(mode) && /^(Getting started|Usage:)/.test(reply.error)) {
          return reject(new Error('This CLI cannot compare repairs in the editor. Choose the matching CLI with Qwain: Select CLI…'));
        }
        if (['answer-gap', 'repair', 'verify'].includes(mode) && /^(Getting started|Usage:)/.test(reply.error)) {
          return reject(new Error('This CLI does not support example repairs. Use Qwain: Select CLI… to choose the executable from the same build as the extension.'));
        }
        return reject(Object.assign(new Error(reply.error), {
          core: true, fieldFix: reply.fieldFix, conflict: reply.conflict,
          example: mode === 'test' ? reply.example : undefined
        }));
      }
      if (agent && (error || reply?.error || reply?.schema !== schema)) {
        return reject(new Error('Cannot read agent.read. Check the saved manifest and the selected CLI.'));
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

// Retain raw module results only for the lifetime of one analysis process.
// Core checks the entire import closure. We also check the exact local text.
function expandIndex(group, reply, prior) {
  const members = new Map(Array.from(group.members.values(), m => [m.path, m.text]));
  const next = new Map();
  if (group.members.get(group.entry)?.path !== reply.entry ||
      !Array.isArray(reply.files) || !Array.isArray(reply.reused)) throw new Error(stale);
  for (const unit of reply.files) {
    if (!members.has(unit.path) || next.has(unit.path)) throw new Error(stale);
    next.set(unit.path, { text: members.get(unit.path), unit });
  }
  for (const path of reply.reused) {
    const old = prior.get(path);
    if (!old || old.text !== members.get(path) || next.has(path)) throw new Error(stale);
    next.set(path, old);
  }
  if (!next.has(reply.entry)) throw new Error(stale);
  reply.files = [...next.values()].map(item => item.unit)
    .sort((a, b) => a.module === b.module ? 0 : a.module < b.module ? -1 : 1);
  reply.schema = 'qwain.project.v1';
  return next;
}

// The process has one fixed operation and accepts only complete snapshots.
// Keep at most one outstanding request. Cancellation retires its transport,
// so a delayed answer can never satisfy a different request.
function session(test = false) {
  let child, binary, pending, idle, probe;
  const aborted = () => Object.assign(new Error(stale), { name: 'AbortError' });
  function close(reason = aborted()) {
    clearTimeout(idle);
    const old = child;
    child = undefined;
    old?.kill();
    const checking = probe;
    probe = undefined;
    checking?.kill();
    pending?.finish(reason);
  }
  function start(file, delta) {
    const args = ['ide', 'project', 'session'];
    if (test) args.push('--test');
    else if (delta) args.push('--delta');
    let units = new Map();
    const proc = spawn(file, args, {
      cwd: __dirname, windowsHide: true, shell: false, stdio: ['pipe', 'pipe', 'ignore']
    });
    binary = file;
    child = proc;
    const failed = () => {
      if (child === proc) close(new Error('Qwain session ended. Check the CLI version.'));
    };
    proc.once('error', failed);
    proc.once('close', failed);
    proc.stdin.on('error', failed);
    proc.stdout.on('error', failed);
    proc.stdout.on('data', chunk => {
      if (child !== proc) return;
      if (!pending || (pending.size += chunk.length) > 4 * 1024 * 1024 + 2) {
        return close(new Error('Qwain session output limit exceeded.'));
      }
      pending.chunks.push(chunk);
      const end = chunk.indexOf(10);
      if (end < 0) return;
      if (end !== chunk.length - 1) return failed();
      let reply;
      try { reply = parse(Buffer.concat(pending.chunks).toString('utf8')); }
      catch { return failed(); }
      if (reply?.schema === 'qwain.project.v1' && typeof reply.error === 'string') {
        units.clear();
        pending.finish(Object.assign(new Error(reply.error), { core: true }));
      } else if (delta) {
        if (reply?.schema !== 'qwain.project.delta.v1') return failed();
        try { units = expandIndex(pending.group, reply, units); }
        catch { return failed(); }
        pending.finish(null, reply);
      } else if (reply?.schema === (test ? 'qwain.project.tests.v1' : 'qwain.project.v1')) {
        pending.finish(null, reply);
      } else return failed();
      idle = setTimeout(close, 120000);
      idle.unref();
    });
  }
  function send(file, group) {
    return new Promise((resolve, reject) => {
      const signal = group.controller.signal;
      if (signal.aborted) throw aborted();
      if (!validPath(file)) throw new Error(setup);
      const data = frame(group);
      if (pending || file !== binary) close();
      clearTimeout(idle);
      const stop = () => close();
      const timer = setTimeout(() => close(new Error('Qwain session timed out.')), test ? 30000 : 6000);
      pending = { group, size: 0, chunks: [], finish(error, reply) {
        pending = undefined;
        clearTimeout(timer);
        signal.removeEventListener('abort', stop);
        if (error) reject(error);
        else resolve(reply);
      }};
      signal.addEventListener('abort', stop, { once: true });
      function write(delta) {
        try {
          if (!child) start(file, delta);
          child.stdin.write(Buffer.byteLength(data) + '\n' + data);
        } catch (e) { close(e); }
      }
      if (test || child) return write(false);
      // Older CLIs read until EOF for an unknown session flag. Negotiate once
      // before opening a long-lived analysis pipe. No workspace data is sent.
      const check = probe = execFile(file, ['help', 'ide'], {
        cwd: __dirname, windowsHide: true, shell: false, encoding: 'utf8', timeout: 5000, maxBuffer: 65536
      }, (err, output) => {
        if (probe !== check) return;
        probe = undefined;
        write(!err && output.includes('--delta'));
      });
      check.stdin.on('error', () => {});
      check.stdin.end();
    });
  }
  return { send, close };
}

function projectSession() {
  const index = session(), tests = session(true);
  return { index, tests, dispose() { index.close(); tests.close(); } };
}

// Normalize only the local drive for comparison. Keep the client's URI for replies.
function projectPathname(url) {
  if (process.platform !== 'win32' || url.host) return url.pathname;
  return url.pathname.replace(/^\/([a-z])(?::|%3a)\//i, (_, drive) => '/' + drive.toUpperCase() + ':/');
}

// An explicit entry URI limits the project to open Qwain buffers in its tree.
// The host only maps returned module names back to those original URI strings.
function projectPath(entry, uri) {
  if (!entry || !uri) return;
  try {
    const base = new URL(entry), doc = new URL(uri);
    if (base.protocol !== 'file:' || doc.protocol !== 'file:' || base.host !== doc.host ||
        doc.search || doc.hash || base.search || base.hash) return;
    const basePath = projectPathname(base), docPath = projectPathname(doc);
    const root = basePath.slice(0, basePath.lastIndexOf('/') + 1);
    if (!docPath.startsWith(root)) return;
    const relative = decodeURIComponent(docPath.slice(root.length));
    if (/^(?:[A-Za-z_]\w*\/)*[A-Za-z_]\w*\.qw(?:ain)?$/.test(relative)) return relative;
  } catch { /* not a project URI */ }
}

function openProject(entry, documents) {
  const members = new Map(), controller = new AbortController();
  for (const { uri, text } of documents) {
    const path = projectPath(entry, uri);
    if (path) members.set(uri, { uri, path, text });
  }
  return { entry, members, controller };
}

// The CLI owns manifest parsing and path checks. Only the files it returns
// enter the frame. An open buffer wins even when its contents are empty.
function diskProject(dir, name, uriFor, documents) {
  const root = uriFor('qwain.toml');
  const group = openProject(root, documents);
  group.buffers = group.members;
  const overlays = new Map(Array.from(group.members.values(), m => [m.path, m]));
  group.load = async file => {
    const snapshot = await request(file, '', 'workspace', { dir, name }, group.controller.signal);
    if (group.controller.signal.aborted) throw new Error(stale);
    const members = new Map();
    const pinned = new Set(snapshot.pinned || []);
    if (pinned.size && !/^[0-9a-f]{64}$/.test(snapshot.lock)) throw new Error(stale);
    for (const { path, source } of snapshot.files) {
      if (typeof path !== 'string' || !/^(?:[A-Za-z_]\w*\/)*[A-Za-z_]\w*\.qw(?:ain)?$/.test(path)) {
        throw new Error(stale);
      }
      const member = overlays.get(path) || { uri: uriFor(path), path, text: source };
      if (pinned.has(path) && member.text !== source) {
        throw Object.assign(new Error('deps.modified ' + path + ' · Use qwain deps preview to try a different version.'), { core: true });
      }
      if (projectPath(root, member.uri) !== path || members.has(member.uri)) throw new Error(stale);
      members.set(member.uri, member);
      if (snapshot.entry === path) group.entry = member.uri;
    }
    if (!members.has(group.entry)) throw new Error(stale);
    group.members = members;
    group.pinned = pinned;
    group.entries = snapshot.entries;
    // Permission to inspect the project never grants permission to share it.
    // Read the saved export again at send time, even if the file watcher is late.
    group.agentFiles = async (cli, signal) => {
      const reply = await request(cli, '', 'agent', { dir }, signal);
      if (group.controller.signal.aborted || !Array.isArray(reply.files)) throw new Error(stale);
      return reply.files;
    };
    // A watcher notification can arrive after Apply. Check the original disk
    // inputs too, including a module that has since opened in an editor.
    group.confirmDisk = async (cli, signal) => {
      const fresh = await request(cli, '', 'workspace', { dir, name }, signal);
      if (group.controller.signal.aborted || JSON.stringify(fresh) !== JSON.stringify(snapshot)) {
        throw new Error(stale);
      }
    };
  };
  return group;
}

function frame({ entry, members }) {
  if (!members.has(entry)) throw new Error('Open the Qwain project entry file first.');
  if (members.size > 32) throw new Error('limit.modules');
  const encode = ({ path, text }) => {
    if (typeof text !== 'string' || Buffer.byteLength(text) > maxSource) throw new Error('limit.source');
    return path + ' ' + Buffer.byteLength(text) + '\n' + text;
  };
  return encode(members.get(entry)) + Array.from(members.values(), m => m.uri === entry ? '' : encode(m)).join('');
}

function signatureOf(fn) {
  const params = fn.params.map(([name, type]) => name + ': ' + type).join(', ');
  const header = fn.name + '(' + params + ') -> ' + fn.result;
  return fn.aggregate ? 'agg ' + header + '\n' + fn.name + '(List[' + fn.params[0][1] + ']) -> ' + fn.result : header;
}

function linkProject(group, report) {
  const byPath = new Map(Array.from(group.members.values(), m => [m.path, m]));
  const modules = new Map(), indices = new Map();
  for (const unit of report.files) {
    const index = { ...unit };
    const member = byPath.get(index.path);
    if (!member || modules.has(index.module)) throw new Error(stale);
    const { uri, text } = member;
    // Keep source ranges for shared modules. Bind names to this snapshot's
    // URIs and callers afresh, leaving previous hovers and references intact.
    locations.set(index, symbols(unit, text).map(s =>
      s.kind === 'function' || s.kind === 'type' ? { ...s, uses: s.uses.map(u => ({ ...u })) } : s));
    index.project = { ...group, path: member.path, modules };
    if (group.pinned?.has(member.path)) delete index.fieldFix;
    indices.set(uri, index);
    const globals = new Map();
    for (const s of symbols(index, text)) {
      if (!['function', 'type'].includes(s.kind)) continue;
      for (const use of s.uses) use.uri = uri;
      s.imported = index.imports.some(i => i.name === s.name);
      if (s.imported) continue;
      const fn = index.functions.find(f => f.name === s.name);
      const signature = fn ? signatureOf(fn) : 'type ' + s.name;
      s.linked = { ...s, uses: [...s.uses], fn, label: signature + '\n' + index.path + ':' + s.owner };
      globals.set(s.name, s.linked);
    }
    modules.set(index.module, { uri, globals });
  }
  for (const [uri, index] of indices) {
    const local = symbols(index, group.members.get(uri).text);
    for (const item of index.imports) {
      const symbol = local.find(s => s.imported && s.name === item.name);
      const target = modules.get(item.module)?.globals.get(item.name);
      if (!symbol || !target || target.kind !== symbol.kind) continue;
      symbol.linked = target;
      target.uses.push(...symbol.uses);
    }
  }
  return indices;
}

async function inspectProject(file, group, uri, signal) {
  const member = (group.buffers || group.members).get(uri);
  group.analysis ??= (async () => {
    if (group.load) await group.load(file);
    const report = group.session ? await group.session.index.send(file, group) :
      await request(file, '', 'inspect', undefined, group.controller.signal, group);
    if (group.controller.signal.aborted) throw new Error(stale);
    return linkProject(group, report);
  })();
  let indices;
  try {
    indices = await group.analysis;
  } catch (e) {
    if (group.buffers && group.members !== group.buffers && !group.members.has(uri)) {
      return request(file, member.text, 'inspect', undefined, signal);
    }
    if (!e.core || !group.members.has(group.entry)) throw e;
    // The parser prefixes a failing dependency with each import line and path.
    let path = group.members.get(group.entry).path, message = e.message, match;
    while ((match = /^\d+ ([\w/]+\.qw(?:ain)?):(.+)$/s.exec(message))) {
      [, path, message] = match;
    }
    throw Object.assign(new Error(path === member.path ? message :
      'project.blocked Check ' + path + ' · ' + message), { core: true });
  }
  // An unrelated open file is still a single document.
  if (!indices.has(uri) && group.pinned?.has(member.path)) {
    throw Object.assign(new Error('project.unreachable ' + member.path + ' · Select an entry that imports this module.'), { core: true });
  }
  return indices.get(uri) || request(file, member.text, 'inspect', undefined, signal);
}

function projectRun(file, index, mode, arg, signal) {
  if (mode === 'inspect') return Promise.resolve(index);
  return request(file, '', mode, arg, signal, index.project);
}

function symbolHover(index, hit) {
  if (hit?.symbol.label) return { range: hit.range, label: hit.symbol.label };
  // A line reducer is passed by name, without parentheses at the call site.
  if (hit?.symbol.kind === 'function') {
    const fn = index.functions.find(f => f.name === hit.symbol.name);
    if (fn) return { range: hit.range, label: signatureOf(fn) };
  }
}

async function recheck(file, index, text, signal) {
  const { entry, members, path } = index.project;
  const next = new Map(members);
  const member = [...members.values()].find(m => m.path === path);
  next.set(member.uri, { ...member, text });
  const result = await request(file, '', 'inspect', undefined, signal, { entry, members: next });
  const checked = result.files.find(f => f.path === path);
  if (!checked || !result.complete) throw new Error('Cannot verify all uses in the project.');
  return checked;
}

function snapshot(doc) {
  const version = doc.version, source = doc.getText();
  return { doc, source, version, current: () => !doc.isClosed && version === doc.version &&
    doc.languageId === 'qwain' && source === doc.getText() };
}

function change(source, fix) {
  const { offset, original, replacement } = fix;
  if (!Number.isSafeInteger(offset) || offset < 0 || typeof original !== 'string' || !original ||
      typeof replacement !== 'string') throw new Error(stale);
  const bytes = Buffer.from(source);
  const start = bytes.subarray(0, offset).toString('utf8').length;
  if (Buffer.byteLength(source.slice(0, start)) !== offset || !source.startsWith(original, start)) {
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
    if (use) return { symbol: symbol.linked || symbol, range: use.range,
      canRename: symbol.rename && index.fullyTyped && !index.diagnostics.length &&
        !index.project?.pinned?.has(index.path) };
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
  const checked = index.project ? await recheck(file, index, next, signal) :
    await request(file, next, 'inspect', undefined, signal);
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
  if (/[#'"]/.test(before)) return;
  if (/(?:^|[^\w.])runtime\.files\.$/.test(before) && /^\s*\(/.test(text.slice(start + word.length))) {
    if (word === 'fold_bytes') return 'runtime.files.fold_bytes(path, initial, step)\n' +
      'Pass each block of up to 65,536 bytes to step(state, chunk: Bytes). Requires files.read and --allow-read PATH.';
    if (word === 'fold_lines') return 'runtime.files.fold_lines(path, initial, step)\n' +
      'Calls step(state, line) for each UTF-8 line. Stops at the first Err. Requires files.read in main.';
    if (word === 'read_bytes') return 'runtime.files.read_bytes(path: str) -> Result[Bytes, IoError]\n' +
      'Reads up to 65,536 bytes exactly. Requires files.read in main and --allow-read PATH.';
    if (word === 'create_bytes') return 'runtime.files.create_bytes(name: str, data: Bytes) -> Result[Unit, IoError]\n' +
      'Creates a new binary file under --out. Requires files.create in main.';
    if (word === 'save_bytes') return 'runtime.files.save_bytes(path: str, data: Bytes) -> Result[Unit, IoError]\n' +
      'Saves after main succeeds. Requires files.save and --allow-save PATH. Read an existing file first with --allow-read PATH.';
    if (word === 'create') return 'runtime.files.create(name: str, text: str) -> Result[Unit, IoError]\n' +
      'Creates a new file under --out. Requires files.create in main.';
    if (word === 'read_text') return 'runtime.files.read_text(path: str) -> Result[str, IoError]\n' +
      'Reads up to 1 MiB of UTF-8, preserving line endings. Requires files.read in main.';
    if (word === 'save') return 'runtime.files.save(path: str, text: str) -> Result[Unit, IoError]\n' +
      'Stages one file for publication after main succeeds. Requires files.save and --allow-save PATH. ' +
      'To update a file, also grant --allow-read PATH and call read_text or read_bytes first.';
  }
  if (before.endsWith('.')) return;
  if (/(?:^|[(,])\s*\+\s*$/.test(before) && /^\s*:/.test(text.slice(start + word.length))) return;
  const fn = index.functions.find(f => f.line === line || f.name === word && /^\s*\(/.test(text.slice(start + word.length)));
  if (fn && (fn.name === word || fn.line === line && fn.name.split('.').pop().replace(/!$/, '') === word)) {
    return signatureOf(fn);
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
    case 'contract.incompatible': return 'No output meets both contracts. ' + field + '.';
    case 'contract.failed': return field ? 'Check the where conditions on ' + field + '.' : 'A contract failed.';
    case 'limit.contract_analysis': return 'Too many contract combinations in this module. Split the module or narrow the input ranges.';
    case 'type.comparison':
      if (/\b(?:Option|Result)\[/.test(field)) {
        return 'Cannot compare ' + field + '. Compare matching types or use else to extract the value first.';
      }
      if (/^(?:int|str|bool) (?:==|!=) List\[|^List\[.+\] (?:==|!=) (?:int|str|bool)$/.test(field)) {
        return 'Cannot compare ' + field + '. Use in or not in to look for one item, or compare two lists.';
      }
      if (field.includes('(')) {
        return 'Cannot compare ' + field + '. Tuples need the same number of fields with matching types at each position.';
      }
      if (/\b(?:List|Dict)\[|\[\]|\{\}/.test(field)) {
        return 'Cannot compare ' + field + '. Use the same collection type on both sides. Check the element or value types too.';
      }
      return field ? 'Invalid operands for ' + field : 'Incompatible operands.';
    case 'type.arithmetic': return field ? 'Invalid operands for ' + field : 'Incompatible operands.';
    case 'type.propagation':
      return 'A bare else return must forward None to an Option or Err to a Result with a compatible error type. Give an explicit return value to handle it here.';
    case 'type.result_annotation':
      return 'Declare both types of ' + field + ' before assigning the other variant, for example var ' + field + ': Result[int, str] = Ok(1).';
    case 'type.membership': return field || 'Expected a collection for membership testing.';
    case 'type.list_index': {
      const actual = field.match(/^expected int or range got (.+)$/);
      return 'Use an integer for one list item or a range for a slice.' +
        (actual ? ' This index has type ' + actual[1] + '.' : '');
    }
    case 'type.index_mismatch': return 'Use two integer positions or two ranges in the branches of this index.';
    case 'loop.arity': {
      const count = /^expected (\d+(?:\.\.\d+)?) got (\d+)$/.exec(field);
      const detail = count ? 'Expected ' + count[1] + (count[1] === '1' ? ' name' : ' names') + ' in for, got ' + count[2] + '. ' : '';
      return detail + 'Use one name per list, range or Bytes input. A dictionary needs two names for its key and value.';
    }
    case 'loop.unbounded': return 'Give one range an end or pair it with a finite collection.';
    case 'type.iterable': return 'A for loop needs a list, a range, Bytes or a dictionary.' + (field ? ' This input has type ' + field + '.' : '');
    case 'match.else': return 'Add an else arm for values that do not match any pattern. A guard can be false.';
    case 'match.missing': return 'Cover ' + field + ' without a guard or add an else arm.';
    case 'match.pattern': return 'Use a pattern that belongs to the type of the matched value.';
    case 'if.missing_else': return 'This binding needs a value when the condition is false. Add an else branch that gives a value or exits.';
    case 'block.missing_value': return 'End this branch with a value for the binding or exit the enclosing function.';
    case 'type.branch': {
      const types = field.split(' vs ');
      return types.length === 2 ? 'The if branch gives ' + types[0] + ' and the else branch gives ' +
        types[1] + '. Both branches must produce the same type.' : message;
    }
    case 'type.tuple_index': return 'These tuple fields have different types. Use a literal position such as row[0] or unpack the fields by name.';
    case 'pattern.arity': return 'The number of fields does not match the pattern. Check the names and use ..rest for extra items of one type.';
    case 'return.missing': return 'A path through ' + field + ' reaches the end without a return. Add a fallback return or cover the remaining branch.';
    case 'type.index': return 'Check the value before the brackets. To read a list inside an Option or Result, unwrap it with else first.';
    case 'type.list_item': {
      const item = /^(\d+) expected (.+) got (.+)$/.exec(field);
      return item ? 'List item ' + item[1] + ' has type ' + item[3] + '. Expected ' +
        item[2] + '. Use a tuple if the fields need different types.' : message;
    }
    case 'type.rest_type': {
      const problem = /^field (\d+) expected (.+) got (.+)$/.exec(field);
      return problem ? 'Tuple field ' + problem[1] + ' has type ' + problem[3] +
        '. The rest list expects ' + problem[2] + '. Give this field a separate name.' : message;
    }
    case 'type.cast':
      if (field === 'Bytes -> str') return 'Cannot convert Bytes -> str directly. Use .to_hex() for hex or .to_utf8() for checked text.';
      return field ? 'Cannot convert ' + field : 'Invalid conversion.';
    case 'type.option_annotation':
    case 'type.pattern_fallback':
    case 'example.conflict': return field;
    case 'operator.unsupported': return 'Unsupported operator ' + field;
    case 'example.property_syntax': return 'Use symmetric(x, y), nondecreasing(x) or nonincreasing(x).';
    case 'example.property_pair': return 'Choose two different parameters with the same type.';
    case 'example.property_parameter': return 'Use a parameter name from this function.';
    case 'example.property_order': return 'An ordering rule needs an integer parameter and an integer result.';
    case 'example.property_literal': return 'Write literal int or bool values here. Checking an example property cannot run code.';
    case 'example.property_signature': return 'Use a pure function with 1–32 required int or bool parameters and an int or bool result.';
    case 'example.property_limit': return 'Use up to eight properties and 64 examples in this block.';
    case 'example.property_duplicate': return 'This property already appears in the same header.';
    case 'type.expected':
      if (field.startsWith('int in ')) return 'Expected an integer in ' + field.slice(7) + '.';
      return 'Expected a value of type ' + field + '.';
    case 'type.dict_conflict': {
      const conflict = /^(\w+) got (.+) \(line (\d+) wrote (.+)\)$/.exec(field);
      if (!conflict) return message;
      const [, name, actual, line, earlier] = conflict;
      return name + ' receives ' + actual + ' here and ' + earlier + ' on line ' + line +
        '. Use one value type for both entries.';
    }
    case 'type.dict_key': {
      const problem = /^(\w+) expected str got (.+)$/.exec(field);
      return problem ? 'Dictionary keys must be strings. This key for ' + problem[1] + ' has type ' + problem[2] + '.' : message;
    }
    case 'typed.dict_annotation': return 'Give the empty dictionary a value type, for example var prices: Dict[str, int] = {}.';
    case 'edit.immutable':
      if (field === 'Tuple') return 'Tuple fields are read-only. Build a new tuple to change a field.';
      if (field === 'Bytes') return 'Bytes are immutable. Edit a List[int] first and pass it to Bytes.from_list().';
      return (field ? field + ' is read-only.' : 'This value is read-only.') +
        ' Use var for a local copy you want to change.';
    case 'stream.reducer': return 'Pass a function name as the third argument to fold_lines or fold_bytes, for example add.';
    case 'stream.signature': return 'Use a pure function such as ' + field +
      '(state: int, line: str) -> Result[int, IoError]. The input and result state types must match.';
    case 'effect.denied': return 'Declare ' + field + ' in the uses list of main.';
    case 'effect.runtime_scope': return 'Only main can use runtime. Pass the data to other functions.';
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
    case 'json.ambiguous_null': return 'Some(None) and None would both become null. Choose one level of absence or use a record with an explicit flag.';
    case 'json.unsupported_type':
      if (field === 'Bytes') return 'Choose a text encoding for Bytes before writing JSON. Use .to_hex() or check the result of .to_utf8().';
      return 'Choose a JSON value such as a record, a list or a dictionary with string keys. Handle a Result before encoding it.';
    case 'json.duplicate': return 'Two dictionary entries would have the same JSON key.';
    case 'limit.json_depth': return 'A JSON value is nested more than 40 levels deep. Check its lists, fields and options.';
    case 'limit.save': return 'A run can save one file. Combine the changes before calling runtime.files.save.';
    case 'limit.source': return 'This file exceeds the 64 KiB limit for Qwain analysis.';
    case 'limit.memory': return 'Qwain exhausted its cumulative value budget. This counts work across the run. ' +
      'Try a smaller input or reduce repeated copies.';
    case 'limit.steps': return 'Qwain reached the execution step limit. Check loop bounds or try a smaller input.';
    case 'limit.calls': return 'Qwain reached the call depth limit. Check the stopping condition for recursive calls.';
    case 'limit.collection': return 'A collection exceeded the item limit. Try a smaller range or list.';
    case 'limit.text': return 'A string exceeded the text limit. Check repeated concatenation.';
    case 'runtime.overflow': return 'An intermediate result is outside the range of int. Check the order of the arithmetic.';
    case 'repair.passed': return 'This example already passes. Select a failing example.';
    case 'repair.outside_slice': return 'Choose an expression that contributed to this failure.';
    case 'repair.changed_example': return 'The edit changes an example’s inputs, receiver or expectations.';
    case 'repair.trace_mismatch': return 'The recording and the example check disagree. No edit was verified.';
    case 'repair.example_failed': return 'An example still fails with this change.';
    case 'repair.example_limit': return 'Check a smaller project. Repair accepts up to 256 examples.';
    case 'repair.site_limit': return 'More than 64 expressions contributed. Start with a failing helper example.';
    case 'repair.value_limit': case 'repair.reply_limit': return 'The review is too large. Try a smaller example.';
    case 'probe.query': case 'probe.range': return 'Use a function name and a finite integer range, such as checkout(0..121).';
    case 'probe.empty': return 'The range has no inputs. Use 100..=100 to check just 100.';
    case 'probe.module': case 'probe.function': return 'Choose a function in the selected entry or one of its imported modules.';
    case 'probe.caller': return 'Choose an unchanged application function. The new example belongs in your project.';
    case 'probe.pure_function': case 'probe.signature': return 'Choose a pure function taking one int and returning int, bool or str.';
    case 'probe.examples_changed': return 'The two versions have different requirements. Check the examples and any helpers they call.';
    case 'probe.single_line': case 'limit.probe_answer': return 'The answer must fit on one UTF-8 line of up to 4096 bytes. Try a smaller result.';
    case 'limit.probe': return 'Only the first 256 pairs were checked. Continue with a smaller range.';
    case 'behavior.no_witness': return 'No difference found within the search limit. The fixes may still disagree. Try another function or add an example.';
    case 'behavior.ambiguous': return 'Several results differ at once. Add an explicit example for the expected result and fields.';
    case 'behavior.unsupported': case 'behavior.unsupported_type': case 'behavior.width':
      return 'Choose a supported pure function or method with examples and scalar inputs. Qwain needs one int or bool result or changed field to compare.';
    case 'behavior.expected_integer': return 'Enter true, false or a signed 64-bit integer.';
    case 'behavior.group_size': return 'Compare two to eight fixes before answering.';
    case 'behavior.duplicate_repair': return 'This fix is already in the comparison.';
    case 'question.stale_revision': return stale;
    case 'edit.invalid_expression': return 'Enter one expression of up to 4096 UTF-8 bytes.';
    case 'edit.unchanged': return 'That expression already has the same syntax tree.';
    case 'why.incomplete_trace': return 'Why reached its recording limit. Try a smaller input or explain one helper function. ' +
      'Run the example separately to check its result.';
    default: return message;
  }
}

// A runtime diagnostic can include a function between the line and code.
// Keep it in the message while exposing the same code in both editors.
function diagnostic(message, example, lineCount) {
  const [, owner, line, fn, raw] = /^(?:(?:([\w.]+):)?(\d+):? )?(?:([\w.]+!?) (?=(?:limit|runtime|json)\.|contract\.failed\b|type\.expected\b))?(.*)$/s.exec(message);
  const location = owner ? owner + ':' + line + ' · ' : '';
  const code = raw.split(' ', 1)[0];
  const prefix = location + (fn ? fn + ' · ' : '');
  const problem = { line: Number(line || 1), code, raw, message: prefix + explainError(raw) };
  if (!Number.isSafeInteger(example?.line) || !(example.line >= 1 && example.line <= lineCount)) return problem;

  // The example belongs to this editor. An imported helper's line does not.
  if (!owner && line && problem.line !== example.line && problem.line > 0 && problem.line <= lineCount) {
    problem.origin = problem.line;
  }
  problem.line = example.line;
  if (fn && !owner && raw === 'contract.failed ' + fn &&
      Number.isSafeInteger(example.clause) && example.clause > 0 &&
      typeof example.actual === 'string' && /^(?:true|false|-?\d{1,19})$/.test(example.actual)) {
    problem.message = prefix + 'Result ' + example.actual + ' violates where condition ' + example.clause + '.';
  }
  return problem;
}

function relatedLocations(problem, conflict, count) {
  if (problem.origin) {
    return [{ line: problem.origin - 1, message: problem.code === 'contract.failed' ? 'Contract checked here' : 'Error reported here' }];
  }
  if (problem.code === 'contract.incompatible') {
    const pair = /^contract\.incompatible (\w+!?) \(L(\d+)\) returns .+? but (\w+!?) \(L(\d+)\) requires /.exec(problem.raw);
    if (!pair) return [];
    const [, from, output, to, input] = pair;
    const links = [
      { line: Number(output) - 1, message: 'Output contract of ' + from },
      { line: Number(input) - 1, message: 'Input contract of ' + to },
    ];
    return links.every(item => Number.isSafeInteger(item.line) && item.line >= 0 && item.line < count) ? links : [];
  }
  if (problem.code !== 'example.conflict' || !conflict || conflict.lines?.[1] !== problem.line) return [];
  return [
    { line: conflict.lines[0] - 1, message: 'Other example · ' + conflict.examples?.[0] },
    { line: conflict.propertyLine - 1, message: 'Example rule · ' + conflict.property }
  ].filter(item => Number.isSafeInteger(item.line) && item.line >= 0 && item.line < count);
}

function commandError(message) {
  const project = /^((?:[A-Za-z_]\w*\/)*[A-Za-z_]\w*\.qw(?:ain)?(?::[\w.]+)?):(\d+ .+)$/s.exec(message);
  const local = project?.[2] || message;
  const d = diagnostic(local);
  if (d.message === d.raw) return message;
  const location = project ? project[1] + ':' + d.line + ' · ' : /^\d+:? /.test(local) ? 'L' + d.line + ' · ' : '';
  return location + d.message + ' (' + d.code + ')';
}

module.exports = { installedPath, request, snapshot, change, typeAt, validPath, stale, setup, maxSource, parse, explainError, fieldRange,
  projectSession, projectPath, openProject, diskProject, inspectProject, projectRun, symbolHover, diagnostic, relatedLocations, commandError,
  fieldEdit, originAt, point, symbols, symbolAt, rename, maxRepairs };
