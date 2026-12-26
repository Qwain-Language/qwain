const { before, test } = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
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
  const declarations = Object.values(snippets).map(expandDefaults);
  for (const source of declarations) {
    assert.match(source, /^(fn|agg|type) /);
    assert.match(source, /\n\t/);
  }
  if (!process.env.QWAIN_BIN) return;

  const executable = path.resolve(process.env.QWAIN_BIN);
  const target = path.join(root, 'target');
  fs.mkdirSync(target, { recursive: true });
  const dir = fs.mkdtempSync(path.join(target, 'qwain-snippets-'));
  const file = path.join(dir, 'snippets.qw');
  t.after(() => {
    fs.unlinkSync(file);
    fs.rmdirSync(dir);
  });
  fs.writeFileSync(file, declarations.join('\n\n') + '\n');
  const run = (...args) => execFileSync(executable, args, { encoding: 'utf8' }).trim();
  assert.match(run('test', file), /5\/5 examples passed/);
  assert.equal(run('run', file, '--typed'), 'Hello, Qwain!');
  t.diagnostic('Qwain ran the five examples and main from the expanded snippets.');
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
