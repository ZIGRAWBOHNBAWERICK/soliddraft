// Code mode in the browser build, driven in headless Chrome as a visitor drives it.
// Usage: node ci/browser-script.mjs CHROME URL OUTDIR
//
// The visitor makes a part and runs script files on it with Run script from the command
// palette: C1 the bolted flange, with six holes and then eight; C2 the bearing block, 40
// and 50 high, and the pin that clashes with it; and C5, five bad scripts on the C4 plate.
// The volumes and masses are the desktop's (crates/soliddraft-app/tests/code_mode.rs, which
// runs the same files). Each bad script must say why, name its line, and leave the plate
// and its saved file as they were.
//
// The report of the last run comes from the read-only `shown_script` export.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CanvasBrowser } from './canvas-browser.mjs';

const [chrome, url, out] = process.argv.slice(2);
if (!chrome || !url || !out) {
  throw new Error('usage: browser-script.mjs CHROME URL OUTDIR');
}
const downloads = path.join(path.resolve(out), 'downloads');
fs.rmSync(downloads, { recursive: true, force: true });
fs.mkdirSync(downloads, { recursive: true });
const NEW_PART = [124, 143];
const SCRIPTS = fileURLToPath(new URL('../crates/soliddraft-app/tests/scripts/', import.meta.url));

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
function check(value, message) { if (!value) throw new Error(message); }
function same(got, wanted, what) {
  check(JSON.stringify(got) === JSON.stringify(wanted), `${what}: ${JSON.stringify(got)}, not ${JSON.stringify(wanted)}`);
}
// What the visitor is doing, on stderr, so a run that stops says where.
const started = Date.now();
function step(what) { console.error(`[${((Date.now() - started) / 1000).toFixed(1)} s] ${what}`); }

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'soliddraft-script-'));
const extra = (process.env.CHROME_ARGS || '').split(/\s+/).filter(Boolean);
let browser;
let runs = 0;

// Runs a script file, changed first when `change` is given, and answers its report.
async function run(v, name, change) {
  let file = path.join(SCRIPTS, name);
  let source = fs.readFileSync(file, 'utf8');
  if (change) {
    check(source.includes(change[0]), `${name} has no ${change[0]}`);
    source = source.replace(...change);
  }
  // Each run prints its own number, so its report is not taken for the one before it.
  const mark = `run ${++runs}`;
  file = path.join(out, name);
  fs.writeFileSync(file, `${source}print("${mark}");\n`);
  const before = await v.eval('window.wasmBindings.shown_script()');
  const began = Date.now();
  await v.choose(file, () => v.command('Run script'));
  for (let t = 0; t < 1200; t++) {
    await v.stopped(name);
    const text = await v.eval('window.wasmBindings.shown_script()');
    const report = text ? JSON.parse(text) : null;
    if (report && (report.printed?.at(-1) === mark || (report.failed && text !== before))) {
      step(`${name} took ${((Date.now() - began) / 1000).toFixed(1)} s: ${report.failed ?? report.volume_mm3}`);
      report.printed?.pop();
      return report;
    }
    await sleep(100);
  }
  await v.shot(`no-report-${name}`);
  throw new Error(`${name}: no report`);
}

async function main() {
  browser = await new CanvasBrowser({
    chrome, profile, size: { width: 1400, height: 813 }, url, out, downloads, extra,
  }).connect();
  const v = await browser.visitor();
  step('load the site, new part');
  await v.load();
  check(await v.eval(`typeof window.wasmBindings.shown_script === 'function'`), 'the build has no script export');
  await v.click(NEW_PART);
  await v.settle(1500);

  const six = await run(v, 'c1-flange.ts');
  same([six.volume_mm3, Math.round(six.mass_g * 10) / 10], [74587.69, 585.5], 'C1 with six holes');
  await v.shot('c1-six');
  const eight = await run(v, 'c1-flange.ts', ['bolts: number = 6', 'bolts: number = 8']);
  same([eight.volume_mm3, eight.printed], [73060.88, ['8 bolt holes']], 'C1 with eight holes');
  await v.settle(1500);
  await v.shot('c1-eight');
  await v.key('z', 'KeyZ', 90, 2);
  await v.settle(1500);
  same((await run(v, 'measure.ts')).volume_mm3, 74587.69, 'C1 after one undo');

  same((await run(v, 'c2-block.ts')).volume_mm3, 210393.22, 'C2 40 high');
  const tall = await run(v, 'c2-block.ts', ['height: number = 40', 'height: number = 50']);
  same([tall.volume_mm3, tall.printed], [263015.61, ['2 bore edges']], 'C2 50 high');
  await v.shot('c2-50');
  await run(v, 'c2-block.ts');
  const pin = await run(v, 'c2-pin.ts');
  same(pin.clashes, [{ bodies: ['Body 1', 'Body 2'], volume_mm3: 360.28 }], 'C2 with the pin');
  await v.shot('c2-pin');

  same((await run(v, 'c4-plate.ts')).volume_mm3, 80360.28, 'the plate');
  const save = label => v.download(label, () => v.key('s', 'KeyS', 83, 2, 's'));
  const saved = fs.readFileSync(await save('the plate'));
  for (const [name, line, says] of [
    ['c5-fillet.ts', 2, 'radius'],
    ['c5-loop.ts', 3, 'ran for more than 5 seconds'],
    ['c5-memory.ts', 4, 'more than 64 MB of memory'],
    ['c5-network.ts', 3, "can't use the network"],
    ['c5-file.ts', 3, "can't read or write files"],
  ]) {
    const report = await run(v, name);
    check(report.failed?.includes(says), `${name}: ${JSON.stringify(report)}`);
    same(report.line, line, `${name}: the line`);
    if (name === 'c5-fillet.ts') await v.shot('c5-fillet');
  }
  same((await run(v, 'measure.ts')).volume_mm3, 80360.28, 'the plate after five bad scripts');
  check(fs.readFileSync(await save('the plate again')).equals(saved), 'the saved plate changed');
  console.log(`Code mode in the browser: C1, C2 and C5 pass in ${runs} script runs with the desktop's volumes and mass.`);
}

try {
  await main();
} catch (error) {
  console.error(error.stack || String(error));
  if (browser?.stderr) console.error(browser.stderr.split('\n').slice(-20).join('\n'));
  process.exitCode = 1;
} finally {
  await browser?.close();
  fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
