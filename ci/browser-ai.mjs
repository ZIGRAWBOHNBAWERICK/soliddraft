// A visitor connects their own AI in the browser build.
//
//   node ci/browser-ai.mjs CHROME URL OUTDIR
//
// Chrome is told that the services' names are this machine, where a stand-in answers over
// TLS with the headers the real services gave a web page on 26 December 2026. So the page's
// own fetch, the browser's preflight and the streamed answer are all real, and no request
// leaves the machine. A wrong key is refused in words, a good one connects, the assistant
// answers, and the key goes only to its own service: never to the site, and not into the
// settings.
//
// The page is served as it will be: with the policy packaging/app-csp.mjs makes for it, which
// lets no other script run beside the keys, and from a site that wants a login. The last part
// uses the AI such a site lends its visitors.
//
// Run Chrome on WebGL: a headless screenshot cannot read a WebGPU canvas. CHROME_ARGS adds
// arguments, THEME=dark starts dark, and SIZE=1280x800 changes the page's size.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { Readable } from 'node:stream';
import { fileURLToPath } from 'node:url';
import { CanvasBrowser } from './canvas-browser.mjs';
import { stopChrome } from './chrome.mjs';

const [chrome, url, out] = process.argv.slice(2);
if (!chrome || !url || !out) throw new Error('usage: browser-ai.mjs CHROME URL OUTDIR');
fs.mkdirSync(out, { recursive: true });
const [width, height] = (process.env.SIZE || '1400x813').split('x').map(Number);
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
function check(value, message) { if (!value) throw new Error(message); }

const GOOD = 'sk-ant-api03-a-good-key-7Qx2';
const GEMINI = 'AIzaSy-a-good-key-m4Rk';
const streams = new URL('../crates/soliddraft-assistant/tests/streams/', import.meta.url);
const stream = name => fs.readFileSync(new URL(`${name}.sse`, streams), 'utf8');
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'soliddraft-ai-'));

execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', '/CN=stand-in',
  '-keyout', path.join(temp, 'key.pem'), '-out', path.join(temp, 'cert.pem')], { stdio: 'ignore' });
const seen = [];
const services = https.createServer({
  key: fs.readFileSync(path.join(temp, 'key.pem')), cert: fs.readFileSync(path.join(temp, 'cert.pem')),
}, (request, response) => {
  let body = '';
  request.on('data', data => { body += data; });
  request.on('end', () => {
    const host = request.headers.host;
    const key = request.headers['x-api-key'] || request.headers['x-goog-api-key'] || request.headers.authorization || '';
    seen.push({ host, method: request.method, url: request.url, key, body });
    const allow = { 'access-control-allow-origin': '*', 'access-control-allow-headers': request.headers['access-control-request-headers'] || '' };
    if (request.method === 'OPTIONS') { response.writeHead(200, { ...allow, 'access-control-allow-methods': 'GET, POST, OPTIONS' }); response.end(); return; }
    const say = (status, value) => { response.writeHead(status, { ...allow, 'content-type': 'application/json' }); response.end(typeof value === 'string' ? value : JSON.stringify(value)); };
    if (!key.includes('good-key')) return say(401, { error: { type: 'authentication_error', message: 'invalid x-api-key' } });
    const claude = host === 'api.anthropic.com';
    // Anthropic answers a page only when it says it means to ask from one.
    if (claude && request.headers['anthropic-dangerous-direct-browser-access'] !== 'true') return say(401, { error: { type: 'authentication_error', message: 'CORS requests must set the header' } });
    if (request.method === 'GET') {
      return say(200, claude
        ? { data: [{ id: 'claude-opus-5-6', display_name: 'Claude Opus 5.6', created_at: '2026-12-21T00:00:00Z', max_tokens: 128000 }, { id: 'claude-sonnet-5-6', display_name: 'Claude Sonnet 5.6', created_at: '2026-12-21T00:00:00Z', max_tokens: 128000 }] }
        : { models: [{ name: 'models/gemini-helium', displayName: 'Gemini Helium', supportedGenerationMethods: ['generateContent'] }] });
    }
    // In pieces, as a real answer comes.
    response.writeHead(200, { ...allow, 'content-type': 'text/event-stream' });
    const text = stream(claude ? 'messages-done' : 'interactions-done');
    let at = 0;
    const more = () => { response.write(text.slice(at, at + 120)); at += 120; if (at < text.length) setTimeout(more, 15); else response.end(); };
    more();
  });
});
await new Promise(resolve => services.listen(0, '127.0.0.1', resolve));
const port = services.address().port;

// The site: the files at URL, behind a login, with the app's own policy.
const root = fileURLToPath(new URL('..', import.meta.url));
const indexFile = path.join(temp, 'index.html');
fs.writeFileSync(indexFile, await (await fetch(url)).text());
const block = execFileSync('node', [path.join(root, 'packaging/app-csp.mjs'), path.join(root, 'site/app/public/_headers'), indexFile], { encoding: 'utf8' });
const policy = block.match(/Content-Security-Policy: (.+)$/m)[1];
let lends = false;
const asked = [];
const site = http.createServer(async (request, response) => {
  const say = (status, text) => { response.writeHead(status, { 'content-type': 'application/json' }); response.end(text); };
  const known = /\blogin=yes\b/.test(request.headers.cookie || '');
  if (request.url.startsWith('/api/')) {
    if (!lends) return say(404, 'not found');
    if (request.url === '/api/info') return known ? say(200, JSON.stringify({ assistant: { on: true, provider: 'House', model: 'house-1' } })) : say(401, 'log in');
    asked.push({ url: request.url, known });
    if (!known) return say(401, 'log in');
    const usage = { input_tokens: 1, output_tokens: 1, cache_creation_input_tokens: 0, cache_read_input_tokens: 0 };
    const done = { id: 'm', model: 'house-1', content: [{ type: 'text', text: 'From the house.' }], stop_reason: 'end_turn', stop_details: null, usage, invalid_inputs: [] };
    return say(200, [{ event: { text_delta: 'From the house.' } }, { done }].map(line => JSON.stringify(line)).join('\n') + '\n');
  }
  const file = await fetch(new URL(request.url, url));
  const headers = { 'content-type': file.headers.get('content-type') || 'application/octet-stream', 'content-security-policy': policy };
  if (request.url.split('?')[0] === '/') headers['set-cookie'] = 'login=yes; HttpOnly; SameSite=Strict; Path=/';
  response.writeHead(file.status, headers);
  Readable.fromWeb(file.body).pipe(response);
});
await new Promise(resolve => site.listen(0, '127.0.0.1', resolve));

const profile = path.join(temp, 'profile');
const names = ['api.anthropic.com', 'generativelanguage.googleapis.com', 'api.openai.com', 'openrouter.ai', 'opencode.ai'];
const extra = (process.env.CHROME_ARGS || '').split(/\s+/).filter(Boolean);
const browser = new CanvasBrowser({
  chrome, profile, size: { width, height }, url: `http://127.0.0.1:${site.address().port}/`, out, downloads: temp,
  extra: [...extra, '--ignore-certificate-errors', `--host-resolver-rules=${names.map(n => `MAP ${n}:443 127.0.0.1:${port}`).join(',')}`],
});
let page;
try {
  await browser.connect();
  page = await browser.visitor();
  await main();
  console.log('PASS a visitor connects their own AI, and the key goes only to its service');
} catch (error) {
  console.error(error.stack || error);
  if (page) await page.shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  await stopChrome(browser.process, async () => browser.send('Browser.close'));
  services.close();
  site.close();
  fs.rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}

async function controls() {
  return JSON.parse(await page.eval('window.wasmBindings.shown_controls()'));
}

async function until(what, done, tries = 120) {
  for (let t = 0; t < tries; t++) {
    const value = await done();
    if (value) return value;
    await sleep(250);
  }
  throw new Error(`never: ${what}`);
}

async function click(name) {
  const at = await until(`the control ${name}`, async () => (await controls())[name]);
  await page.click([at.x, at.y]);
}

// A paste as the browser delivers one: the clipboard's text in a paste event.
async function paste(text) {
  await page.eval(`(() => { const data = new DataTransfer(); data.setData('text/plain', ${JSON.stringify(text)});
    (document.activeElement || document).dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true })); })()`);
  await page.settle(500);
}

function kept(name) {
  return page.eval(`localStorage.getItem(${JSON.stringify(name)})`);
}

async function main() {
  if (process.env.THEME === 'dark') {
    await page.load();
    await page.eval(`localStorage.setItem('soliddraft-settings', JSON.stringify({ appearance: { theme: 'dark' } }))`);
  }
  await page.load();
  await page.command('AI settings');
  await until('the page of services', async () => (await controls())['Connect Claude']);
  await page.shot('1-nothing-connected');
  check(!(await controls())['Connect OpenCode'], 'OpenCode is not offered in a page it does not answer');

  await click('Connect Claude');
  await paste('sk-ant-api03-this-is-the-wrong-one');
  await until('the wrong key to be refused', async () => seen.some(r => r.method === 'GET' && r.key.includes('wrong')));
  await page.settle(1500);
  await page.shot('2-wrong-key');
  check(await kept('soliddraft-anthropic-api-key') === null, 'a wrong key is not kept');

  await click('Claude key');
  await page.key('a', 'KeyA', 65, 2);
  await paste(GOOD);
  await until('Claude to connect', async () => (await controls())['Disconnect Claude']);
  await click('Connect Gemini');
  await paste(GEMINI);
  await until('Gemini to connect', async () => (await controls())['Use Gemini']);
  await page.shot('3-two-connected');
  check(await kept('soliddraft-anthropic-api-key') === GOOD, 'the key is kept in this browser');
  const settings = await kept('soliddraft-settings');
  check(settings.includes('gemini') && !settings.includes('good-key'), 'the settings hold the choice and no key');
  await click('Use your own agent');
  await page.settle(1200);
  await page.shot('4-agents');
  await click('Preferences: Done');

  // The panel: ask, change the service in its header, ask again.
  await page.key('F9', 'F9', 120, 8);
  await until('the panel', async () => (await controls())['AI in use']);
  await page.type('how many?');
  await page.key('Enter', 'Enter', 13, 0, '\r');
  await until('Claude to be asked', async () => seen.some(r => r.host === 'api.anthropic.com' && r.body.includes('how many?')));
  await page.settle(2500);
  await page.shot('5-answer');
  await click('AI in use');
  await page.settle(800);
  await page.shot('6-switch');
  await click('Switch to Gemini');
  await page.type('and with this one?');
  await page.key('Enter', 'Enter', 13, 0, '\r');
  const second = await until('Gemini to be asked', async () => seen.find(r => r.url.endsWith('/interactions') && r.body.includes('and with this one?')));
  check(second.body.includes('how many?') && second.body.includes('Done: 2.'), 'the conversation goes on with the other service');
  await page.settle(2500);
  await page.shot('7-other-answer');

  // Everything survives a reload, and nothing reached the wrong place.
  await page.load();
  await page.command('AI settings');
  await until('both to be connected after a reload', async () => { const c = await controls(); return c['Disconnect Claude'] && c['Disconnect Gemini']; });
  await click('Disconnect Claude');
  check(await kept('soliddraft-anthropic-api-key') === null, 'Disconnect forgets the key');
  for (const request of seen) {
    check(!request.url.includes('good-key') && !request.body.includes('good-key'), 'a key is only ever in its header');
    if (request.key.includes('7Qx2')) check(request.host === 'api.anthropic.com', `Claude's key went to ${request.host}`);
    if (request.key.includes('m4Rk')) check(request.host === 'generativelanguage.googleapis.com', `Gemini's key went to ${request.host}`);
  }
  check(seen.some(r => r.method === 'OPTIONS'), 'the browser asked each service first');

  // A visitor with no key of their own uses the site's AI, with their login there.
  lends = true;
  await page.eval('localStorage.clear()');
  await page.load();
  await page.key('F9', 'F9', 120, 8);
  await until("the panel with the site's AI", async () => (await controls())['AI in use']);
  await page.type('who are you?');
  await page.key('Enter', 'Enter', 13, 0, '\r');
  await until("the site's AI to be asked", async () => asked.length > 0);
  check(asked[0].known, 'the question reached the site without the visitor\'s login');
  await page.settle(1500);
  await page.shot('8-the-site-s-own');

  const refused = browser.events.filter(e => e.method === 'Log.entryAdded' && /Content Security Policy/i.test(e.params.entry.text));
  check(!refused.length, `the page's policy refused something it needs: ${refused[0]?.params.entry.text}`);
}
