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

// An observation may contain strings, records or a receiver. Only bounded
// numbers from this file belong in a message to the model.
function impact(report, edit) {
  const { target, replacement, exampleLine } = edit;
  const site = report.sites?.find(s => s.path === '' && s.target === target);
  const t = report.trials?.[0];
  if (report.status !== 'explained' || report.path !== '' || report.failure?.line !== exampleLine ||
      report.probes !== 1 || report.trials?.length !== 1 || t?.path !== '' ||
      t.target !== target || t.replacement !== replacement || !site ||
      ['offset', 'original', 'line'].some(k => site[k] !== edit[k])) throw new Error(core.stale);
  if (t.status !== 'rejected') return;
  const count = n => Number.isSafeInteger(n) && n >= 0 && n <= 256;
  if (![report.total, report.failures, t.fixed, t.regressed, t.remaining].every(count) ||
      t.fixed + t.remaining !== report.failures || t.regressed > report.total - report.failures ||
      t.selected?.line !== exampleLine || !!t.regression !== (t.regressed > 0) ||
      !t.regressed && !t.remaining) throw new Error(core.stale);
  const parts = [t.fixed + ' fixed, ' + t.regressed + ' regressed, ' + t.remaining + ' still failing.'];
  for (const row of [t.selected, t.regression, t.unresolved]) {
    if (!row) continue;
    if (row.path !== '' || !Number.isSafeInteger(row.line) || row.line < 1 ||
        typeof row.passed !== 'boolean') throw new Error(core.stale);
    const status = row === t.regression ? ' now fails.' : row.passed ? ' now passes.' : ' still fails.';
    parts.push('The example on line ' + row.line + status);
    if (!row.field && [row.expected, row.after, row.before].every(Number.isSafeInteger)) {
      parts.push('Expected ' + row.expected + ', got ' + row.after + ' (was ' + row.before + ').');
      if (row.inputs?.length && row.inputs.length <= 4 && row.inputs.every(Number.isSafeInteger)) {
        parts.push('Inputs ' + JSON.stringify(row.inputs) + '.');
      }
    }
  }
  return parts.join(' ');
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
    // A project target can be in a different module from the failing example.
    // Only ask Core about a line that belongs to the reviewed source itself.
    if (edit.exampleLine !== undefined) {
      const report = await run(source, 'repair', {
        line: edit.exampleLine, explain: { target: edit.target, replacement: edit.replacement }
      });
      const hint = impact(report, edit);
      if (hint) return hint;
      // Preserve the existing fixed syntax/type hints for a failed trial.
    }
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
    if (msg.startsWith('type.list_index ')) return 'Use xs[0] for one item or xs[0..2] for a slice.';
    if (msg.startsWith('type.branch ')) return 'Make both branches of the if expression produce the same type.';
    if (msg.startsWith('type.comparison ') && /\b(?:Option|Result)\[/.test(msg)) return 'Compare matching types or extract the value with else first.';
    if (msg.startsWith('type.comparison ') && /\b(?:List|Dict)\[|\[\]|\{\}|\(/.test(msg)) return 'Compare matching collection types. To look for an item in a list, use in or not in.';
    if (msg === 'type.propagation') return 'Check the return type before forwarding None or Err with else return.';
    if (msg.startsWith('type.result_annotation ')) return 'Declare both the success and error types of the mutable Result.';
    if (msg.startsWith('loop.arity ')) return 'Count one name per list, range or Bytes input and two per dictionary.';
    if (msg === 'match.else' || msg.startsWith('match.missing ')) return 'Cover the remaining patterns without a guard or add an else arm.';
    if (msg === 'if.missing_else') return 'Supply the value for the false branch or exit that path.';
    if (msg === 'type.tuple_index') return 'Select a tuple field with a literal index or unpack the tuple.';
    if (msg === 'pattern.arity') return 'Match the number of fields or collect the extra items with ..rest.';
    if (msg.startsWith('return.missing ')) return 'Check the path where the condition is false or the loop runs zero times.';
    if (msg.startsWith('type.list_item ')) return 'Give the list one element type. A tuple can hold fields of different types.';
    if (msg.startsWith('type.rest_type ')) return 'Give fields of different types separate names. Each item in the rest list must have the same type.';
    if (/^type\.arithmetic(?: |$)/.test(msg)) return 'Use matching numeric types for arithmetic or add two strings. Convert each term explicitly for mixed inputs.';
    if (/^type\.comparison(?: |$)/.test(msg)) return 'Compare values of the same type. Booleans support == and !=.';
    if (/^type\.membership(?: |$)/.test(msg)) return 'Put a collection or range on the right of in.';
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
