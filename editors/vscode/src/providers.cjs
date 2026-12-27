'use strict';
const http = require('node:http');
const os = require('node:os');
const { isIPv4 } = require('node:net');
const { maxReply } = require('./models.cjs');

// No tool list, workspace handles, history or follow-up messages.
async function editorModels(vscode) {
  if (!vscode.lm?.selectChatModels) return [];
  const choices = await vscode.lm.selectChatModels({});
  return choices.map(model => ({
    id: 'editor/' + model.vendor + '/' + model.id,
    label: [model.vendor, model.id].map(s => String(s).replace(/[^\w .:/@+-]/g, '_')).join(' / '),
    async send(message, signal) {
      const token = new vscode.CancellationTokenSource();
      const cancel = () => token.cancel();
      signal.throwIfAborted();
      signal.addEventListener('abort', cancel, { once: true });
      try {
        const request = [vscode.LanguageModelChatMessage.User(message)];
        const response = await model.sendRequest(request, {}, token.token);
        const parts = [];
        let size = 0;
        for await (const part of response.text) {
          signal.throwIfAborted();
          if (typeof part !== 'string' || (size += Buffer.byteLength(part)) > maxReply ||
              parts.length >= 4096) throw new Error('Invalid response');
          parts.push(part);
        }
        return parts.join('');
      } finally {
        signal.removeEventListener('abort', cancel);
        token.cancel();
        token.dispose();
      }
    }
  }));
}

// Use the extension host's own Ollama setting, never a project URL. Accept
// only literal addresses assigned to this machine, with no DNS or redirects.
function endpoint(value = process.env.OLLAMA_HOST || '127.0.0.1:11434') {
  const parsed = /^(?:http:\/\/)?(localhost|[\d.]+)(?::(\d{1,5}))?\/?$/.exec(value);
  if (!parsed) return;
  const host = ['localhost', '0.0.0.0'].includes(parsed[1]) ? '127.0.0.1' : parsed[1];
  const port = Number(parsed[2] || 11434);
  if (!isIPv4(host) || port < 1 || port > 65535) return;
  if (host !== '127.0.0.1' && !Object.values(os.networkInterfaces()).flat().some(n => n?.address === host)) return;
  return host + ':' + port;
}

function local(address, path, body, signal) {
  return new Promise((resolve, reject) => {
    if (!address || endpoint(address) !== address) throw new Error('Invalid Ollama host');
    signal.throwIfAborted();
    const [hostname, port] = address.split(':');
    const request = http.request({
      hostname, port, path, signal, agent: false, method: body ? 'POST' : 'GET',
      headers: body ? { 'Content-Type': 'application/json' } : {}
    }, response => {
      const chunks = [];
      let size = 0;
      response.on('error', reject);
      if (response.statusCode !== 200) {
        response.destroy();
        return reject(new Error('Ollama request failed'));
      }
      response.on('data', chunk => {
        if ((size += chunk.length) > 1024 * 1024) return response.destroy(new Error('Response too large'));
        chunks.push(chunk);
      });
      response.on('end', () => {
        try { resolve(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks)))); }
        catch { reject(new Error('Invalid Ollama response')); }
      });
    });
    request.on('error', reject);
    request.end(body && JSON.stringify(body));
  });
}

const installed = m => typeof m?.name === 'string' && /^[a-zA-Z0-9_./:-]{1,160}$/.test(m.name) &&
  !/cloud/i.test(m.name) && !m.remote_model && !m.remote_host && /^[0-9a-f]{64}$/.test(m.digest);

async function ollamaModels(address, signal) {
  const controller = new AbortController();
  const abort = () => controller.abort();
  const timer = setTimeout(abort, 5000);
  signal.throwIfAborted();
  signal.addEventListener('abort', abort, { once: true });
  try {
    const tags = await local(address, '/api/tags', null, controller.signal);
    return tags.models.filter(installed).map(model => ({
      id: 'ollama/' + model.digest,
      label: model.name + ' @ ' + address,
      async send(message, signal, beforePost) {
        const latest = await local(address, '/api/tags', null, signal);
        if (!latest.models.some(m => installed(m) && m.name === model.name && m.digest === model.digest)) {
          throw new Error('Model changed');
        }
        // The export can be withdrawn while the service lists its models.
        if (beforePost) await beforePost(signal);
        signal.throwIfAborted();
        const reply = await local(address, '/api/chat', {
          model: model.name, messages: [{ role: 'user', content: message }],
          stream: false, think: false, keep_alive: '30s', options: { num_predict: 512 },
          format: { type: 'object', additionalProperties: false, required: ['target', 'replace'],
            properties: { target: { type: 'string' }, replace: { type: 'string' } } }
        }, signal);
        if (reply.done !== true || reply.done_reason === 'length' || reply.message?.role !== 'assistant' ||
            typeof reply.message.content !== 'string' || Buffer.byteLength(reply.message.content) > maxReply) {
          throw new Error('Incomplete reply');
        }
        return reply.message.content;
      }
    }));
  } finally {
    signal.removeEventListener('abort', abort);
    clearTimeout(timer);
  }
}

module.exports = { endpoint, editorModels, ollamaModels };
