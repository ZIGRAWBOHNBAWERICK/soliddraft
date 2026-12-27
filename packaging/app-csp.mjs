// The content security policy of the app, for Cloudflare Pages' _headers file:
//
//   node packaging/app-csp.mjs HEADERS INDEX
//
// The app keeps the keys a visitor pastes, so a script that got into its page could read them.
// Its policy is the site's, without leave for scripts written into the page: the few that Trunk
// writes there are named by their hash. It may compile WebAssembly, start the kernel's worker,
// and send a visitor's requests to the AI service they connect, at any address or on their own
// computer.

import { createHash } from 'node:crypto';
import fs from 'node:fs';

const [headers, index] = process.argv.slice(2);
if (!headers || !index) throw new Error('usage: app-csp.mjs HEADERS INDEX');
const site = fs.readFileSync(headers, 'utf8').match(/^  Content-Security-Policy: (.+)$/m)?.[1];
if (!site) throw new Error(`${headers} has no content security policy`);
const page = fs.readFileSync(index, 'utf8');

const hashes = [];
for (const [, attributes, text] of page.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)) {
  if (!/\ssrc\s*=/i.test(attributes)) hashes.push(`'sha256-${createHash('sha256').update(text).digest('base64')}'`);
}
const handler = page.replace(/<script\b[\s\S]*?<\/script>|<style\b[\s\S]*?<\/style>/gi, '').match(/<[^>]*\son\w+\s*=[^>]*>/i);
if (handler) throw new Error(`a script in an attribute would not run: ${handler[0]}`);

const more = {
  'script-src': sources => [...sources.filter(s => s !== "'unsafe-inline'"), "'wasm-unsafe-eval'", ...hashes],
  'connect-src': sources => [...sources, 'https:', 'http://localhost:*', 'http://127.0.0.1:*'],
};
const rules = site.split(';').map(rule => rule.trim().split(/\s+/)).filter(([name]) => name);
for (const name of Object.keys(more)) if (!rules.some(rule => rule[0] === name)) throw new Error(`the site has no ${name}`);
const policy = rules.map(([name, ...sources]) => [name, ...(more[name]?.(sources) ?? sources)].join(' '));
console.log(`\n/app/*\n  ! Content-Security-Policy\n  Content-Security-Policy: ${[...policy, "worker-src 'self' blob:"].join('; ')}`);
