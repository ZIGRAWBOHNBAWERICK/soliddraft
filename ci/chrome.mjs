// Headless Chrome for the browser checks. Every check starts its browser here.
//
// A browser outlived a check that was cut off. It was started in a process group of its own,
// so the signal that ended the check never reached it, and only the check's own code would
// have stopped it. A check that is killed runs no code. So each browser has a keeper: this
// file run as a process of its own. The keeper leads the browser's process group and reads
// a pipe from the check. The system closes that pipe however the check ends (it returns,
// crashes, gets a signal, is killed or loses its terminal), and the keeper then kills the
// whole group. It does the same when the browser exits, and after LIFETIME for a check that
// hangs, say on a connection it lost.
//
// Chromium's helpers write into the profile until they exit, and killing the browser
// process alone leaves them running: one was still writing there while a check deleted
// the profile, which failed with ENOTEMPTY after every check had passed. So a check
// closes the browser through the DevTools protocol, which ends its helpers, and then
// kills whatever is left of its process group before the profile goes.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const KEEPER = fileURLToPath(import.meta.url);
// The longest time limit of a browser check's step in CI.
const LIFETIME = 30 * 60 * 1000;

export function startChrome(chrome, args, lifetime = LIFETIME) {
  const child = spawn(process.execPath, [KEEPER, '--keep', String(lifetime), chrome, ...args],
    { stdio: ['pipe', 'ignore', 'pipe'], detached: true });
  let said = '';
  child.stderr.on('data', data => { said = (said + data).slice(-4000); });
  // A browser that ends unasked leaves the check waiting for answers that never come.
  child.once('exit', () => {
    if (child.stopping) return;
    console.error(`The browser ended while the check was using it.\n${said}`);
    process.exit(1);
  });
  return child;
}

// The port Chrome answers DevTools on, once it has written it in its profile. On a machine
// that has not run it yet, the first start can take a good part of a minute.
export async function devtoolsPort(profile, patience = 90 * 1000) {
  const file = path.join(profile, 'DevToolsActivePort');
  for (const end = Date.now() + patience; Date.now() < end; await within(100)) {
    const [port] = fs.existsSync(file) ? fs.readFileSync(file, 'utf8').split('\n') : [];
    if (port) return port;
  }
  throw new Error('Chrome did not open its DevTools port');
}

const within = ms => new Promise(resolve => setTimeout(resolve, ms));
const running = child => child.exitCode === null && child.signalCode === null;

// Kills the browser and every helper at once, as a crash would.
export function killGroup(child) {
  child.stopping = true;
  try {
    process.kill(-child.pid, 'SIGKILL');
  } catch (error) {
    if (error.code !== 'ESRCH') throw error;
  }
}

// `close`, when given, asks the browser to close itself, as DevTools' Browser.close does.
export async function stopChrome(child, close) {
  child.stopping = true;
  if (running(child)) {
    const exited = new Promise(resolve => child.once('exit', resolve));
    if (close) await Promise.race([close().catch(() => {}), within(5000)]);
    await Promise.race([exited, within(10000)]);
  }
  killGroup(child);
}

function keep(lifetime, chrome, args) {
  const end = () => process.kill(-process.pid, 'SIGKILL');
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(signal, end);
  process.stdin.on('end', end).on('error', end).resume();
  setTimeout(end, lifetime);
  spawn(chrome, args, { stdio: ['ignore', 'ignore', 'inherit'] })
    .on('exit', end)
    .on('error', error => { console.error(error.message); end(); });
}

if (process.argv[1] === KEEPER && process.argv[2] === '--keep') {
  const [lifetime, chrome, ...args] = process.argv.slice(3);
  keep(Number(lifetime), chrome, args);
}
