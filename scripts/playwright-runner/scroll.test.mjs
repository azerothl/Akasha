import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

test('compact snapshots prioritize visible content and preserve abbreviated titles', { timeout: 30000 }, async t => {
  const server = createServer((_, res) => {
    res.setHeader('Content-Type', 'text/html; charset=utf-8');
    res.end(`<nav>${'Menu '.repeat(2000)}</nav><main><h1>Latest News</h1>
      <a href="/news" title="Full article title">Full ...</a>
      <p>${'Text '.repeat(40)}</p><p hidden>Invisible</p></main>`);
  });
  t.after(() => server.close());
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const child = spawn(process.execPath, [fileURLToPath(new URL('run.mjs', import.meta.url))]);
  t.after(() => child.kill());
  let output = '';
  child.stdout.on('data', chunk => { output += chunk; });
  const commands = [
    { cmd: 'init' },
    { cmd: 'configure_policy', params: { allowed_domains: ['127.0.0.1'], blocked_domains: [] } },
    { cmd: 'navigate', params: { url: 'http://127.0.0.1:' + server.address().port, allow_http: true } },
    { cmd: 'snapshot', params: { compact: true, scroll: false } },
  ];
  child.stdin.end(commands.map(cmd => JSON.stringify(cmd)).join('\n') + '\n');
  await once(child, 'close');
  const { text } = JSON.parse(output.trim().split('\n')[3]).result;
  assert.match(text, /Full article title/);
  assert.match(text, /Latest News/);
  assert.doesNotMatch(text, /Menu|Invisible/);
});

test('snapshot finds content loaded on scroll and stops at the bottom', { timeout: 60000 }, async t => {
  const server = createServer((_, res) => {
    res.setHeader('Content-Type', 'text/html; charset=utf-8');
    res.end(`<div style="height:2500px">Start</div>
      <script>addEventListener('scroll', () => {
        if (scrollY > 900) document.body.append('Tarif été 42 €');
      })</script>`);
  });
  server.listen(0, '127.0.0.1');
  t.after(() => server.close());
  await once(server, 'listening');
  const child = spawn(process.execPath, [fileURLToPath(new URL('run.mjs', import.meta.url))]);
  t.after(() => child.kill());
  let output = '';
  child.stdout.on('data', chunk => { output += chunk; });
  const commands = [
    { cmd: 'init' },
    { cmd: 'configure_policy', params: { allowed_domains: ['127.0.0.1'], blocked_domains: [] } },
    { cmd: 'navigate', params: { url: 'http://127.0.0.1:' + server.address().port, allow_http: true } },
    { cmd: 'snapshot' },
    { cmd: 'snapshot', params: { scroll: true, find: 'TARIF ÉTÉ' } },
    { cmd: 'snapshot', params: { scroll: true, find: 'missing' } },
  ];
  child.stdin.end(commands.map(cmd => JSON.stringify(cmd)).join('\n') + '\n');
  await once(child, 'close');
  const rows = output.trim().split('\n').map(line => JSON.parse(line));
  for (const row of rows) assert.ok(row.ok, row.error);
  assert.doesNotMatch(rows[3].result.text, /42 €/);
  assert.match(rows[4].result.text, /Match after 2 scrolls[\s\S]*42 €/);
  assert.match(rows[5].result.text, /no further movement/);
});
