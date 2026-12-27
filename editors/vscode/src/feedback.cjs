'use strict';
const core = require('./core.cjs');

// Only the reviewed source and the candidate enter this checker. Never use a
// project frame, a caller's trace or a diagnostic from the project replay.
const maxInt = '9223372036854775807';

function probes(index, line) {
  const fn = index.functions?.filter(f => f.line <= line).sort((a, b) => b.line - a.line)[0];
  if (!fn?.canDistinguish || !/^[a-zA-Z_]\w*$/.test(fn.name) ||
      !fn.params.every(([, type]) => type === 'int')) return [];
  // Fixed inputs, independent of the caller. Verify the original can run on
  // each input before blaming a proposed replacement for a new overflow.
  if (fn.params.length === 1) return [fn.name + '(' + maxInt + ')'];
  if (fn.params.length === 2) return [fn.name + '(' + maxInt + ', 5)', fn.name + '(5, ' + maxInt + ')'];
  return [];
}

// A retry can leave the machine. Select fixed guidance only after the
// isolated parser rejects the edit. Never copy tokens from its diagnostic.
function syntaxHint(message, expression) {
  const prefix = 'This expression did not parse. ';
  if (message === 'syntax.mixed_logic') {
    return prefix + 'Group and / or explicitly with parentheses, for example (a and b) or c.';
  }
  // Avoid guessing which tokens in a string or template are code.
  if (!/['"#]/.test(expression)) {
    if (message === 'syntax.expected else' && /\belif\b/.test(expression)) {
      return prefix + 'In one expression, replace elif with a nested if: if a: first else: if b: second else: last.';
    }
    const condition = expression.search(/\bif\b/);
    const fallback = expression.search(/\belse\b/);
    if (condition >= 0 && fallback > condition &&
        ['syntax.trailing', 'syntax.expected else', 'syntax.expected :', 'syntax.expected ,'].includes(message)) {
      if (message === 'syntax.trailing' && !expression.includes(':') && condition > 0) {
        return prefix + 'Put the condition first. Change "value if test else other" to "if test: value else: other". Use both colons.';
      }
      return prefix + 'Put the condition first. Write if condition: value else: other. Use both colons.';
    }
  }
  return prefix + 'Check Qwain syntax.';
}

async function explain(binary, source, edit, signal) {
  const changed = core.change(source, edit).text;
  const run = (text, mode, arg) => core.request(binary, text, mode, arg, signal);
  const overflow = e => e.core && core.diagnostic(e.message).code === 'runtime.overflow';
  let index;
  try {
    index = await run(source, 'inspect');
  } catch (e) {
    if (!e.core) throw e;
    return; // Imports may need private modules. Never resolve them here.
  }
  try {
    const test = await run(changed, 'test');
    const failure = test.failures?.[0];
    if (failure) {
      const expected = Number.isSafeInteger(failure.expected) && Number.isSafeInteger(failure.actual)
        ? ' Expected ' + failure.expected + ', got ' + failure.actual + '.' : '';
      return 'The example on line ' + failure.line + ' still fails.' + expected;
    }
  } catch (e) {
    if (!e.core) throw e;
    if (overflow(e)) return 'An example in this file overflowed a signed 64-bit integer.';
    // Do not echo arbitrary text, paths or model-controlled diagnostics.
    const msg = e.message.replace(/^(?:\d+:? )+(?:[\w.]+!? (?=(?:type|syntax|name)\.))?/, '');
    if (msg.startsWith('syntax.')) return syntaxHint(msg, edit.replacement);
    if (msg.startsWith('type.dict_conflict ')) return 'Use the same value type as the other writes to this dictionary.';
    if (msg.startsWith('type.dict_key ')) return 'Use a string key for a Qwain dictionary.';
    if (msg === 'type.arithmetic') return 'Invalid arithmetic. Qwain cannot add a boolean to an integer. ' +
      'Use matching numeric types and an explicit if condition: value else: other.';
    if (msg.startsWith('name.unknown_function')) return 'Unknown function. Use the functions defined in the file or basic operators.';
    if (/^(type|name)\./.test(msg)) return 'Check the types and names in your expression.';
    return;
  }
  for (const call of probes(index, edit.line)) {
    try {
      await run(source, 'call', call);
    } catch (e) {
      if (!e.core) throw e;
      continue;
    }
    try {
      await run(changed, 'call', call);
    } catch (e) {
      if (!e.core) throw e;
      if (overflow(e)) return 'Generated input ' + call + ' caused signed 64-bit overflow. ' +
        (edit.replacement.includes('//') ? 'Consider using the quotient and remainder before adding.' :
          'Check intermediate results as well as the final value.');
    }
  }
}

module.exports = { explain };
