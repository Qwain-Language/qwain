const { before, test } = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const textmate = require('vscode-textmate');
const onig = require('vscode-oniguruma');
const manifest = require('../package.json');
const config = require('../language-configuration.json');

const extension = path.resolve(__dirname, '..');
const root = path.resolve(extension, '../..');
const [grammarSpec] = manifest.contributes.grammars;
let grammar;

before(async () => {
  const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'));
  await onig.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength));
  const registry = new textmate.Registry({
    onigLib: Promise.resolve(onig),
    loadGrammar: async scope => {
      if (scope !== grammarSpec.scopeName) return null;
      const file = path.join(extension, grammarSpec.path);
      return textmate.parseRawGrammar(fs.readFileSync(file, 'utf8'), file);
    },
  });
  grammar = await registry.loadGrammar(grammarSpec.scopeName);
});

function expectToken(line, text, scope, state = textmate.INITIAL) {
  const { tokens } = grammar.tokenizeLine(line, state);
  const actual = tokens.map(t => [line.slice(t.startIndex, t.endIndex), t.scopes.at(-1)]);
  assert.ok(actual.some(([s, name]) => s === text && name === scope + '.qwain'),
    JSON.stringify({ line, text, scope, actual }));
}

test('both suffixes share the same grammar, snippets and indentation rules', () => {
  expectToken('rules Supply for Order:', 'rules', 'storage.type');
  expectToken('rules Supply for Order:', 'Supply', 'entity.name.type');
  expectToken('let packet: Bytes = text.bytes()', 'Bytes', 'support.type');
  expectToken('examples where symmetric(x, y):', 'examples', 'keyword.control.examples');
  const [language] = manifest.contributes.languages;
  assert.deepEqual(language.extensions, ['.qw', '.qwain']);
  assert.equal(language.id, grammarSpec.language);
  assert.equal(language.id, manifest.contributes.snippets[0].language);
  const options = manifest.contributes.configurationDefaults['[' + language.id + ']'];
  assert.equal(options['editor.insertSpaces'], false);
  assert.equal(options['editor.tabSize'], 4);
  assert.equal(options['editor.detectIndentation'], true);
  assert.equal(config.comments.lineComment, '#');
  const indent = new RegExp(config.indentationRules.increaseIndentPattern);
  const dedent = new RegExp(config.indentationRules.decreaseIndentPattern);
  for (const code of ['fn test():', '\texamples:', '\tif total >= 50:  # boundary',
    'let xs = [', '[', 'if label == "#":', "if tag == '#':  # tag"]) {
    assert.ok(indent.test(code), code);
  }
  for (const code of ['## Why:', '\t# ignored:', 'return x  # why:', 'return "end:"']) {
    assert.ok(!indent.test(code), code);
  }
  for (const code of ['\t):', '    ]', '}']) assert.ok(dedent.test(code));
});

test('record additions have a distinct plus, including shorthand and block fields', () => {
  const record = 'Player(..person, +team, +score: x + y)';
  expectToken(record, '+', 'keyword.operator.field-add');
  expectToken(record, 'team', 'variable.other.property');
  expectToken(record, 'score', 'variable.other.property');
  expectToken(record, '+', 'keyword.operator.arithmetic');
  expectToken('\t\t+team  # new', '+', 'keyword.operator.field-add');
  expectToken('\t\t+score', 'score', 'variable.other.property');
  expectToken('return bonus +team', '+', 'keyword.operator.arithmetic');
});

function expandDefaults({ body, prefix }) {
  const fields = { 0: '' };
  const source = body.join('\n')
    .replace(/\$\{(\d+):([^}]+)\}/g, (_, key, value) => (fields[key] = value))
    .replace(/\$(\d+)/g, (_, key) => fields[key]);
  assert.doesNotMatch(source, /\$|undefined|^ +/m, prefix);
  if (prefix === 'examples') {
    return 'fn twice(x: int) -> int:\n' + source.replace(/^/gm, '\t') + '\n\treturn x * 2';
  }
  return source;
}

test('snippet defaults expand to Qwain declarations with tab indents', t => {
  const snippets = require(path.join(extension, manifest.contributes.snippets[0].path));
  const declarations = new Map(Object.values(snippets).map(s => [s.prefix, expandDefaults(s)]));
  for (const source of declarations.values()) {
    assert.match(source, /^(fn|agg|type) /);
    assert.match(source, /\n\t/);
  }
  if (!process.env.QWAIN_BIN) return;

  const executable = path.resolve(process.env.QWAIN_BIN);
  const target = fs.realpathSync(os.tmpdir());
  const dir = fs.mkdtempSync(path.join(target, 'qwain-snippets-'));
  t.after(() => {
    assert.equal(path.dirname(fs.realpathSync(dir)), target);
    fs.rmSync(dir, { recursive: true, force: true });
  });
  const run = (...args) => execFileSync(executable, args, {
    cwd: dir, encoding: 'utf8', windowsHide: true, stdio: 'pipe'
  }).trim();
  // The streaming snippet has its own main. Its two tests need no file access.
  fs.writeFileSync(path.join(dir, 'stream.qw'), declarations.get('fold_lines'));
  declarations.delete('fold_lines');
  fs.writeFileSync(path.join(dir, 'snippets.qw'), [...declarations.values()].join('\n\n') + '\n');
  assert.match(run('test', 'snippets.qw'), /7\/7 examples passed/);
  assert.equal(run('run', 'snippets.qw', '--typed'), 'Hello, Qwain!');
  assert.match(run('test', 'stream.qw', '--typed'), /2\/2 examples passed/);
  fs.writeFileSync(path.join(dir, 'amounts.txt'), '40\r\ntwo\r\n2');
  assert.throws(() => run('run', 'stream.qw', '--typed', '--allow-read', 'amounts.txt', '--out', 'result'),
    error => error.status === 1 && error.stderr.includes('line 2 Expected an integer'));
  assert.equal(fs.existsSync(path.join(dir, 'result')), false);
});

test('list edits and runtime files have distinct tokens without a CLI', () => {
  const hosted = 'fn main() -> Result[Unit, IoError] uses [crypto.verify, channel.read, channel.write]:';
  for (const effect of ['crypto.verify', 'channel.read', 'channel.write']) {
    expectToken(hosted, effect, 'support.constant.effect');
  }
  expectToken('runtime.channel.receive()', 'receive', 'support.function');
  expectToken('runtime.channel.remaining()', 'remaining', 'support.function');
  expectToken('runtime.crypto.verify_ml_dsa_65(m, s)', 'verify_ml_dsa_65', 'support.function');
  expectToken('runtime.channel.send(m)', 'send', 'support.function');
  expectToken('runtime.files.send(m)', 'send', 'entity.name.function.call');
  const header = 'fn main() -> Result[Unit, IoError] uses [files.read, files.create, files.save, console.write]:';
  for (const effect of ['files.read', 'files.create', 'files.save', 'console.write']) {
    expectToken(header, effect, 'support.constant.effect');
  }
  for (const method of ['fold_lines', 'fold_bytes', 'read_lines', 'read_text', 'read_bytes', 'create_bytes', 'save_bytes', 'create', 'save']) {
    expectToken('runtime.files.' + method + '(', method, 'support.function');
    expectToken('store.files.' + method + '(', method, 'entity.name.function.call');
  }
  expectToken('edit matrix[i][^1] as item:', 'edit', 'keyword.control');
  expectToken('row.push!(7)', '!', 'storage.modifier.mutating');
  const effects = grammar.tokenizeLine('fn main() -> Result[Unit, IoError] uses [').ruleStack;
  expectToken('\tfiles.read, files.save,', 'files.save', 'support.constant.effect', effects);
  const first = grammar.tokenizeLine('fn main() -> Unit uses [files.read').ruleStack;
  expectToken('\t, files.save]:', 'files.save', 'support.constant.effect', first);
  const more = grammar.tokenizeLine('\tfiles.read,', effects).ruleStack;
  expectToken('\tconsole.write]:', 'console.write', 'support.constant.effect', more);
  const closed = grammar.tokenizeLine('\tconsole.write]:', more).ruleStack;
  expectToken('\treturn runtime.files.save("out.json", text)', 'save', 'support.function', closed);
  expectToken('\treturn runtime.files.save("out.json", text)', 'save', 'support.function', more);
  const unfinished = grammar.tokenizeLine('fn main() -> Unit uses [files.read,').ruleStack;
  expectToken('fn next() -> int:', 'next', 'entity.name.function', unfinished);
});

test('contracts, declarations, mutation, comparison, and typed holes', () => {
  const method = 'override fn Team.review!(score: Score) -> Result[int, Failure]:';
  expectToken(method, 'Team', 'entity.name.type');
  expectToken(method, 'review', 'entity.name.function');
  expectToken(method, '!', 'storage.modifier.mutating');
  expectToken(method, 'Result', 'support.type');
  expectToken('pub agg sum(item: int) -> int:', 'sum', 'entity.name.function');
  expectToken('import tournament.score.report', 'tournament.score.report', 'entity.name.namespace');
  expectToken('fn withdraw @Withdrawal:', 'Withdrawal', 'entity.name.type.contract');
  expectToken('self@Premium.passed()', 'Premium', 'entity.name.type.contract');
  expectToken('if item!=None:', '!=', 'keyword.operator.comparison');
  expectToken('item.set_score!(?points)', '!', 'storage.modifier.mutating');
  expectToken('item.set_score!(?points)', '?points', 'variable.language.hole');
  expectToken('return ?', '?', 'variable.language.hole');
});

test('numbers, division and ranges stay distinct from comments and field access', () => {
  expectToken('7 // 3 # quotient', '//', 'keyword.operator.arithmetic');
  expectToken('7 // 3 # quotient', '# quotient', 'comment.line.number-sign');
  expectToken('\t## Заказ', '## Заказ', 'comment.line.documentation');
  expectToken('0..=100', '..=', 'keyword.operator.range');
  expectToken('scores[^2..]', '^', 'keyword.operator.range');
  expectToken('scores[^2..]', '..', 'keyword.operator.range');
  expectToken('3.0 => 0.3 +- 0.01', '0.3', 'constant.numeric');
  expectToken('3.0 => 0.3 +- 0.01', '+-', 'keyword.operator.arithmetic');
  expectToken('score -> int', '->', 'keyword.operator.arrow');
  expectToken('5 => 0', '=>', 'keyword.operator.arrow');
});

test('string fields, literal braces, escaped quotes, and incomplete edits', () => {
  const line = String.raw`return "# {{raw}} {row.team} \"ok\"\n" # end`;
  expectToken(line, '# ', 'string.quoted.double');
  expectToken(line, '{{', 'constant.character.escape');
  expectToken(line, 'row.team', 'variable.other.readwrite');
  expectToken(line, '\\"', 'constant.character.escape');
  expectToken(line, '\\n', 'constant.character.escape');
  expectToken(line, '# end', 'comment.line.number-sign');
  expectToken("return '# {name}'", 'name', 'variable.other.readwrite');
  for (const broken of ['return "{unfinished', "return 'unfinished"]) {
    expectToken('return 0', 'return', 'keyword.control', grammar.tokenizeLine(broken).ruleStack);
  }
});

function* sources(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) yield* sources(file);
    else if (entry.isFile() && /\.qw(ain)?$/.test(file)) yield file;
  }
}

test('real Qwain files tokenize line-by-line without losing declarations', t => {
  let files = 0, lines = 0, declarations = 0;
  for (const folder of ['examples', 'std']) {
    for (const file of sources(path.join(root, folder))) {
      files++;
      let stack = textmate.INITIAL;
      for (const line of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
        lines++;
        const result = grammar.tokenizeLine(line, stack);
        assert.ok(!result.stoppedEarly, file);
        stack = result.ruleStack;
        const fn = /^\s*(?:(?:pub|override)\s+)?(?:fn|agg)\s+(?:\w+\.)?(\w+)/.exec(line);
        if (fn) {
          declarations++;
          assert.ok(result.tokens.some(token =>
            token.scopes.includes('entity.name.function.qwain') &&
            line.slice(token.startIndex, token.endIndex) === fn[1]), file + ': ' + line);
        }
      }
    }
  }
  assert.ok(files > 0 && declarations > 0);
  t.diagnostic(files + ' files, ' + lines + ' lines, ' + declarations + ' functions and aggregates');
});
