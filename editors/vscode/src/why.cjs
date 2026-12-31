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


const code = v => escape(value(v));
const call = r => escape(r.function) + '(' + r.inputs.map(code).join(', ') + ')';
const id = n => Number.isSafeInteger(n) && n > 0 ? n : 0;

function describe(s) {
  const op = s.operation;
  const name = s.action === 'after' ? 'after.' + s.name : s.name;
  const parts = [name, s.expression].filter(Boolean).map(escape);
  if (s.action === 'edit') parts.unshift('edit found');
  if (s.action === 'update') parts.unshift('update');
  if (s.action === 'match') parts.unshift('arm ' + escape(s.arm));
  if (op) parts.push([code(op.left), escape(op.operator), code(op.right)].join(' '));
  return (parts.join(' · ') || escape(s.action)) + ' → <b>' + code(s.value) + '</b>';
}

// Event IDs are local to one recording. Source visits use a separate index.
function jump(side, n, text) {
  return `<button data-jump="${side}-${id(n)}" title="Show event #${id(n)} in Trace">${text}</button>`;
}

const pageSize = 100;

function navigation(start, count, label) {
  if (count <= pageSize) return '';
  const end = Math.min(start + pageSize, count);
  const control = (name, at) => `<button data-start="${at}"${at < 0 || at >= count || at === start ? ' disabled' : ''}>${name}</button>`;
  return `<div class="pager">${control('First', 0)}${control('Previous', start - pageSize)}
    <span>${label} ${start + 1}–${end} of ${count}</span>
    ${control('Next', end)}${control('Last', Math.floor((count - 1) / pageSize) * pageSize)}</div>`;
}

// Keep the full recording in the extension. All pages use the same event
// numbers and original source indexes, including the filtered result path.
function view(r, side, offset, modules, paired) {
  const events = new Map(r.steps.map((step, i) => [step.id, { step, index: offset + i }]));
  const all = [...events.keys()];
  const selected = new Set(r.selected || all);
  const path = all.filter(n => selected.has(n));
  // Long recordings link straight to the result and its latest dependencies.
  // Keep the remaining decisions on the same pageable list, including on older CLIs.
  const overview = Array.isArray(r.overview) ? [...r.overview].reverse() : [];
  const evidence = [...new Set([...overview, ...(r.decisions || []), ...(r.roots || [])])]
    .filter(n => events.has(n));
  const layers = (r.layers || []).flatMap((row, i) => row.map(n => ({ n, layer: i + 1 })));
  const links = (ids, label) => ids.length ? label + ' ' + ids.map(n => jump(side, n, '#' + id(n))).join(' ') : '';
  function traceRow(n) {
    const { step: s, index } = events.get(n);
    const source = (s.module ? escape(s.module) + ' ' : '') + 'L' + id(s.line);
    const location = s.module && !modules?.has(s.module) ? source :
      `<button data-index="${index}" title="Go to source">${source}</button>`;
    const deps = [links(s.data, 'Data'), links(s.control, 'Control')].filter(Boolean);
    const other = !selected.has(n);
    return `<li id="s${side}-${id(n)}" tabindex="-1" class="${other ? 'outside' : ''}">
      <header>#${id(n)} · ${location} · ${escape(s.function)} · ${escape(s.action)}${other ? ' · outside result' : ''}</header>
      <code>${describe(s)}</code><footer>${deps.join(' · ')}</footer></li>`;
  }
  function evidenceRow(n) {
    const { step: s } = events.get(n);
    return `<div class="evidence">${jump(side, n, '#' + id(n))} <span>${escape(s.function)} · L${id(s.line)}</span>
      <code>${describe(s)}</code></div>`;
  }
  function layerRows(items) {
    const rows = new Map();
    for (const { n, layer } of items) {
      const { step: s } = events.get(n);
      const name = s.action === 'after' ? 'after.' + s.name : s.name || (s.action === 'return' ? 'result' : s.action);
      const v = s.action === 'return' && !s.depth ? r.actual : s.value;
      const scope = s.depth ? escape(s.function) + ' #' + id(s.call) + ' · ' : '';
      if (!rows.has(layer)) rows.set(layer, []);
      rows.get(layer).push(jump(side, n, `${scope}${escape(name)} = <b>${code(v)}</b>`));
    }
    return [...rows].map(([layer, cells]) =>
      `<div class="layer"><span>${layer}</span><div>${cells.join('')}</div></div>`).join('');
  }
  function page({ tab, start = 0, focus, filtered = false }) {
    if (!['Summary', 'Layers', 'Trace'].includes(tab) || typeof filtered !== 'boolean') return;
    if (focus !== undefined) {
      if (tab !== 'Trace' || !Number.isSafeInteger(focus) || !events.has(focus)) return;
      if (!selected.has(focus)) filtered = false;
    }
    const items = tab === 'Summary' ? evidence : tab === 'Layers' ? layers : filtered ? path : all;
    if (focus !== undefined) start = Math.floor(items.indexOf(focus) / pageSize) * pageSize;
    if (!Number.isSafeInteger(start) || start < 0 || start % pageSize || (start && start >= items.length)) return;
    const rows = items.slice(start, start + pageSize);
    const controls = navigation(start, items.length, tab === 'Layers' ? 'Values' : 'Events');
    const body = tab === 'Summary' ? rows.map(evidenceRow).join('') :
      tab === 'Layers' ? layerRows(rows) : '<ol>' + rows.map(traceRow).join('') + '</ol>';
    return { side, tab, filtered, focus, html: controls + body + controls };
  }
  const expected = r.example ? `<div>Expected <b>${code(r.example.expected)}</b> · example L${id(r.example.line)}</div>` : '';
  const state = ['before', 'after', 'expected_after'].filter(k => r[k] !== undefined)
    .map(k => `<div>${k.replace('_', ' ')} <code>${code(r[k])}</code></div>`).join('');
  const fix = !paired && r.status === 'failed' && Number.isSafeInteger(r.example?.line) ?
    '<button class="fix" data-index="-1">Preview fix…</button>' : '';
  const content = tab => `<div class="content" tabindex="-1">${page({ tab }).html}</div>`;
  const html = `<article data-side="${side}">
    <strong class="${escape(r.status)}">${escape(r.status)}</strong>
    <h1>${call(r)} → ${code(r.actual)}</h1>${expected}${state}${fix}
    <section data-page="Summary"><h2>${overview.length ? 'Result and recent steps' : 'Selected result'}</h2>${content('Summary')}</section>
    <section data-page="Layers" hidden><h2>Named values by dependency</h2>${content('Layers')}</section>
    <section data-page="Trace" hidden><h2>${events.size} events · ${selected.size} on the result path</h2>
      ${selected.size < events.size ? '<label><input type="checkbox"> Only show the result path</label>' : ''}
      ${content('Trace')}</section>
  </article>`;
  return { html, page };
}

// Build an explicit, single-input trial from the recorded arguments only.
// Skip receivers, omitted defaults, composites and any non-literal spelling.
function trials(pair) {
  const { left, right } = pair;
  const literal = x => typeof x === 'boolean' || Number.isSafeInteger(x) ||
    (typeof x?.$integer === 'string' && /^-?\d{1,19}$/.test(x.$integer));
  const inputs = r => r.steps.filter(s => !s.depth && s.action === 'input');
  if (!left || !right || left.before !== undefined || right.before !== undefined ||
      !/^[a-zA-Z_][a-zA-Z_0-9]*$/.test(left.function) || left.function !== right.function ||
      left.inputs.length !== right.inputs.length || !left.inputs.every(literal) || !right.inputs.every(literal)) return [];
  const a = inputs(left), b = inputs(right);
  if (a.length !== left.inputs.length || b.length !== right.inputs.length ||
      a.some((s, i) => s.name !== b[i].name || value(s.value) !== value(left.inputs[i]) ||
        value(b[i].value) !== value(right.inputs[i]))) return [];
  const changed = [];
  for (const [i, s] of a.entries()) {
    if (value(s.value) === value(b[i].value)) continue;
    const args = left.inputs.slice();
    args[i] = right.inputs[i];
    changed.push({ name: s.name, call: left.function + '(' + args.map(value).join(',') + ')' });
  }
  return changed.length > 1 ? changed : [];
}

function compare(pair, probes) {
  const { left, right, decision } = pair;
  const heads = [left, right].map((r, i) =>
    `<div><span>${i ? 'B' : 'A'}</span><code>${call(r)} → <b>${code(r.actual)}</b></code>
    ${r.after !== undefined ? '<div>after <code>' + code(r.after) + '</code></div>' : ''}</div>`).join('');
  const reason = decision ? '<h2>First differing decision</h2>' +
    [decision.left, decision.right].map((s, i) =>
      `<div class="evidence">${jump(i, s.id, (i ? 'B' : 'A') + ' #' + id(s.id))}
       <span>${escape(s.function)} · L${id(s.line)}</span><code>${describe(s)}</code></div>`).join('') :
    pair.changed ? '<p>No differing decision found on the selected paths.</p>' : '';
  const inputs = r => new Map(r.steps.filter(s => !s.depth && s.action === 'input')
    .map(s => [s.name, s]));
  const b = inputs(right);
  const changes = [];
  for (const [name, a] of inputs(left)) {
    const next = b.get(name);
    if (!next || a.value === undefined || next.value === undefined || value(a.value) === value(next.value)) continue;
    const index = probes.findIndex(p => p.name === name);
    const trial = index < 0 ? '' :
      `<button class="trial" data-trial="${index}" title="${escape(probes[index].call)}">Try only ${escape(name)}</button>
       <output id="trial${index}" aria-live="polite"></output>`;
    changes.push(`<div>${escape(name)} ${jump(0, a.id, code(a.value))} → ${jump(1, next.id, code(next.value))} ${trial}</div>`);
  }
  return `<section data-page="Compare"><h1>${pair.changed ? 'Different outcomes' : 'Same outcome'}</h1>
    <div class="pair">${heads}</div>${reason}
    ${changes.length ? '<h2>Changed input previews</h2>' + changes.join('') +
      (probes.length ? '<p>Each trial runs A again with one input from B. All other inputs stay fixed.</p>' :
        '<p>These are observed differences between the two calls.</p>') : ''}</section>`;
}

function render(report, modules) {
  const nonce = randomBytes(18).toString('base64');
  const paired = report.schema === 'qwain.why.views.compare.v1';
  const views = paired ? [view(report.left, 0, 0, modules, true),
    view(report.right, 1, report.left.steps.length, modules, true)] : [view(report, 0, 0, modules, false)];
  const probes = paired ? trials(report) : [];
  const screens = views.map(v => v.html).join('') + (paired ? compare(report, probes) : '');
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; style-src 'nonce-${nonce}'; base-uri 'none'; form-action 'none'">
  <style nonce="${nonce}">
    body{padding:0 1.15rem 2rem;max-width:52rem;margin:auto;line-height:1.55;overflow-wrap:anywhere}
    h1{font:600 1.25rem var(--vscode-editor-font-family);margin:.35rem 0 .75rem}
    h2{font-size:1em;margin:1.5rem 0 .6rem}
    header,footer,p,span{color:var(--vscode-descriptionForeground)}
    strong{letter-spacing:.08em;text-transform:uppercase;font-size:.85em}
    .failed{color:var(--vscode-errorForeground)}
    .passed{color:var(--vscode-testing-iconPassed)}
    .trial{margin:.5rem .85rem;text-decoration:underline}
    button:disabled{opacity:.6;cursor:default}
    button{font:inherit;background:transparent;color:var(--vscode-textLink-foreground);border:none;cursor:pointer;padding:0;text-align:left;overflow-wrap:anywhere}
    button:hover{text-decoration:underline}
    button:focus-visible,li:focus{outline:1px solid var(--vscode-focusBorder);outline-offset:2px}
    .fix{background:var(--vscode-button-background);color:var(--vscode-button-foreground);padding:.35rem .8rem;margin-top:.7rem}
    nav{display:flex;flex-wrap:wrap;gap:.8rem;margin-bottom:1.2rem;border-bottom:1px solid var(--vscode-panel-border);
        position:sticky;top:0;background:var(--vscode-editor-background);z-index:1}
    nav button{padding:.75rem 0;border-bottom:2px solid transparent;color:inherit}
    nav button[aria-pressed=true]{border-color:var(--vscode-focusBorder);font-weight:600}
    .sides{margin-bottom:1rem}.sides button{padding:.2rem .65rem}
    .sides [aria-pressed=true]{background:var(--vscode-button-background);color:var(--vscode-button-foreground)}
    .pair>div,.evidence,.layer{padding:.8rem 0;border-bottom:1px solid var(--vscode-panel-border)}
    .pair span,.evidence button,.layer span{margin-right:.8rem}
    .evidence code{display:block;margin-top:.25rem}
    .layer{display:flex;align-items:baseline}
    .layer button{padding:.4rem .65rem;margin:.2rem .3rem .2rem 0;border-radius:4px;
        background:var(--vscode-textCodeBlock-background);font-family:var(--vscode-editor-font-family);max-width:100%}
    ol{list-style:none;padding:0;margin:1rem 0}
    li{padding:.65rem .9rem;border-left:2px solid var(--vscode-textLink-foreground);scroll-margin-top:6rem}
    li.outside{border-color:var(--vscode-panel-border)}
    li:focus{background:var(--vscode-textBlockQuote-background)}
    .content{scroll-margin-top:6rem}
    .pager{display:flex;flex-wrap:wrap;gap:.8rem;margin:.75rem 0;align-items:baseline}
    .pager button{padding:.2rem 0}
    .pager button:disabled{text-decoration:none}
  </style></head><body>
  <nav aria-label="Why views"><button data-tab="Summary">Summary</button><button data-tab="Layers">Layers</button>
    <button data-tab="Trace">Trace</button>${paired ? '<button data-tab="Compare">Compare</button>' :
      '<button data-action="compare">Compare…</button>'}</nav>
  ${paired ? '<div class="sides"><button data-select="0">Call A</button><button data-select="1">Call B</button></div>' : ''}
  ${screens}
  <script nonce="${nonce}">
    const api = acquireVsCodeApi();
    const channel = document.currentScript.nonce;
    const all = selector => document.querySelectorAll(selector);
    const sides = document.querySelector('.sides');
    let side = '0', page = sides ? 'Compare' : 'Summary';
    function show() {
      if (sides) sides.hidden = page === 'Compare';
      for (const a of all('article')) a.hidden = a.dataset.side !== side || page === 'Compare';
      for (const s of all('section')) s.hidden = s.dataset.page !== page;
      for (const b of all('[data-tab]')) b.setAttribute('aria-pressed', b.dataset.tab === page);
      for (const b of all('[data-select]')) b.setAttribute('aria-pressed', b.dataset.select === side);
    }
    function request(section, start, focus) {
      const filtered = !!section.querySelector('input')?.checked;
      api.postMessage({page: {side: Number(section.closest('article').dataset.side),
        tab: section.dataset.page, start, focus, filtered}});
    }
    for (const input of all('input')) input.onchange = () => request(input.closest('section'), 0);
    function reveal(node) {
      node.focus({preventScroll:true});
      node.scrollIntoView({block:'center'});
    }
    window.addEventListener('message', ({data}) => {
      if (data?.channel === channel && data.page) {
        const p = data.page;
        const section = document.querySelector('article[data-side="' + p.side + '"] section[data-page="' + p.tab + '"]');
        const input = section.querySelector('input');
        if (input) input.checked = p.filtered;
        const content = section.querySelector('.content');
        // Only the extension can send a page for this panel. Every value
        // and source label uses the same escaping as the initial view.
        content.innerHTML = p.html;
        if (section.hidden || section.closest('article').hidden) return;
        if (p.focus) reveal(document.getElementById('s' + p.side + '-' + p.focus));
        else {
          content.focus({preventScroll:true});
          content.scrollIntoView({block:'start'});
        }
        return;
      }
      if (!Number.isSafeInteger(data?.trial)) return;
      const out = document.getElementById('trial' + data.trial);
      if (!out) return;
      out.textContent = data.result;
      for (const b of all('[data-trial]')) b.disabled = false;
    });
    document.addEventListener('click', event => {
      const button = event.target.closest('button');
      if (!button) return;
      const d = button.dataset;
      if (d.start !== undefined) return request(button.closest('section'), Number(d.start));
      if (d.index !== undefined) return api.postMessage(Number(d.index));
      if (d.action === 'compare') return api.postMessage('compare');
      if (d.trial !== undefined) {
        for (const b of all('[data-trial]')) b.disabled = true;
        return api.postMessage({trial: Number(d.trial)});
      }
      if (d.jump) {
        const [target, number] = d.jump.split('-');
        side = target;
        page = 'Trace';
        show();
        const node = document.getElementById('s' + d.jump);
        if (node) reveal(node);
        else request(document.querySelector('article:not([hidden]) section[data-page="Trace"]'), 0, Number(number));
        return;
      }
      if (d.tab) page = d.tab;
      if (d.select) side = d.select;
      show();
      window.scrollTo(0, 0);
    });
    show();
  </script></body></html>`;
  function page(query) {
    if (!Number.isSafeInteger(query?.side)) return;
    const result = views[query.side]?.page(query);
    if (result) return { channel: nonce, page: result };
  }
  return { html, page, trials: probes };
}
module.exports = { value, failure, render, trials };
