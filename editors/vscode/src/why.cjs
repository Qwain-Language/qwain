'use strict';
const { randomBytes } = require('node:crypto');

function value(v) {
  if (v === undefined) return '…';
  if (v === null) return '()';
  if (Array.isArray(v)) return '[' + v.map(value).join(', ') + ']';
  if (typeof v !== 'object') return JSON.stringify(v);
  if (v.$integer) return v.$integer;
  if (v.tuple) return '(' + v.tuple.map(value).join(', ') + ')';
  if (v.variant) return v.variant + (v.values.length ? '(' + v.values.map(value).join(', ') + ')' : '');
  if (v.start !== undefined) return value(v.start) + (v.inclusive ? '..=' : '..') + (v.end == null ? '' : value(v.end));
  const fields = Object.entries(v.fields || v.dict || {}).map(([k, x]) => k + ': ' + value(x)).join(', ');
  return v.record ? v.record + '(' + fields + ')' : '{' + fields + '}';
}

function failure(row) {
  const messages = row.state.map(s => `${s.field} expected ${value(s.expected)}, got ${value(s.actual)}`);
  if (!messages.length || value(row.actual) !== value(row.expected)) {
    messages.unshift(`Expected ${value(row.expected)}, got ${value(row.actual)}`);
  }
  return messages.join(' · ');
}

const escape = s => String(s).replaceAll('&', '&amp;').replaceAll('<', '&lt;')
  .replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#39;');

function render(report, modules) {
  const nonce = randomBytes(18).toString('base64');
  const code = v => escape(value(v));
  const call = report.function + '(' + report.inputs.map(value).join(', ') + ')';
  const expected = report.example ? `<div>Expected <b>${code(report.example.expected)}</b> · example L${report.example.line}</div>` : '';
  const state = ['before', 'after', 'expected_after'].filter(k => report[k] !== undefined)
    .map(k => `<div>${k.replace('_', ' ')} <code>${code(report[k])}</code></div>`).join('');
  const steps = report.steps.map((s, i) => {
    const op = s.operation;
    const calculation = op ? [code(op.left), escape(op.operator), code(op.right)].join(' ') : '';
    const expr = s.expression || s.name || s.function;
    const deps = [['value', s.data], ['branch', s.control]].filter(([, ids]) => ids.length)
      .map(([label, ids]) => label + ' from ' + ids.map(n => `<a href="#s${n}">#${n}</a>`).join(', ')).join(' · ');
    const label = (s.module ? escape(s.module) + ' ' : '') + 'L' + s.line;
    const location = s.module && !modules?.has(s.module) ? label :
      `<button data-index="${i}" title="Go to source">${label}</button>`;
    return `<li id="s${s.id}"><span class="id">${s.id}</span>
      <header>${location} ${escape(s.function)} · ${escape(s.action)}</header>
      <code>${escape(expr)} ${calculation ? ' · ' + calculation : ''} → <b>${code(s.value)}</b></code>
      <footer>${deps}</footer></li>`;
  }).join('');
  return `<!doctype html><html lang="en"><head><meta charset="utf-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; style-src 'nonce-${nonce}'; base-uri 'none'; form-action 'none'">
  <style nonce="${nonce}">
    body{padding:1.6rem;max-width:48rem;margin:auto;line-height:1.6;overflow-wrap:anywhere}
    h1{font:600 1.4rem var(--vscode-editor-font-family);margin:.4rem 0}
    b,a,.id,button{color:var(--vscode-textLink-foreground)}
    header,footer{font-size:.92em;color:var(--vscode-descriptionForeground)}
    strong{text-transform:uppercase;letter-spacing:.1em;font-size:.84em}
    .failed{color:var(--vscode-errorForeground)}
    button{font:inherit;background:transparent;border:none;text-decoration:underline;cursor:pointer;padding:0}
    button:focus-visible,a:focus-visible{outline:1px solid var(--vscode-focusBorder)}
    .fix{background:var(--vscode-button-background);color:var(--vscode-button-foreground);text-decoration:none;padding:.35rem .8rem;margin-top:.7rem}
    ol{list-style:none;padding:0;margin:1.6rem .8rem}
    li{position:relative;padding:0 0 1.45rem 1.65rem;border-left:1px solid var(--vscode-textLink-foreground)}
    li:last-child{border:none}li:target{background:var(--vscode-textBlockQuote-background)}
    .id{position:absolute;left:-.92rem;text-align:center;border:1px solid;border-radius:50%;width:1.8rem;line-height:1.8rem;background:var(--vscode-editor-background)}
  </style></head><body>
  <strong class="${escape(report.status)}">Qwain · Why? / ${escape(report.status)}</strong>
  <h1>${escape(call)} → ${code(report.actual)}</h1>${expected}${state}
  ${report.status === 'failed' && !modules ? '<button class="fix" data-index="-1">Preview fix…</button>' : ''}
  <ol>${steps}</ol>
  <script nonce="${nonce}">
    const api = acquireVsCodeApi();
    for (const button of document.querySelectorAll('button'))
      button.addEventListener('click', () => api.postMessage(Number(button.dataset.index)));
  </script></body></html>`;
}
module.exports = { value, failure, render };
