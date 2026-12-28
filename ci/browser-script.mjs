// Code mode in the browser build, driven in headless Chrome as a visitor drives it.
// Usage: node ci/browser-script.mjs CHROME URL OUTDIR
//
// The visitor makes a part and runs script files on it with Run script from the command
// palette: C1 the bolted flange, with six holes and then eight; C2 the bearing block, 40
// and 50 high, and the pin that clashes with it; and C5, five bad scripts on the C4 plate.
// The volumes and masses are the desktop's (crates/soliddraft-app/tests/code_mode.rs, which
// runs the same files). Each bad script must say why, name its line, and leave the plate
// and its saved file as they were. Then come programs that would hold or break the page: the
// kernel worker runs them, so the page draws on, stops them at their time, and Cancel works.
//
// The part and its script in step: C3 the stepped shaft, whose seat the visitor makes 22 in
// the values table and whose script the visitor replaces in its panel, and C4 the plate drawn
// by hand, which becomes a script and is made 12 thick. The text of the part's script comes
// from the read-only `shown_part_script` export.
//
// Standard parts: a screw made from the form and made longer, and a splined shaft and its hub
// placed in an assembly from the same form.
//
// Plastic parts: the agreed housing, whose draft the visitor makes 2 degrees in the values
// table, and the Draft check window on it.
//
// The report of the last run comes from the read-only `shown_script` export.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CanvasBrowser, startTile } from './canvas-browser.mjs';

const [chrome, url, out] = process.argv.slice(2);
if (!chrome || !url || !out) {
  throw new Error('usage: browser-script.mjs CHROME URL OUTDIR');
}
const downloads = path.join(path.resolve(out), 'downloads');
fs.rmSync(downloads, { recursive: true, force: true });
fs.mkdirSync(downloads, { recursive: true });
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
  let source = fs.readFileSync(path.join(SCRIPTS, name), 'utf8');
  if (change) {
    check(source.includes(change[0]), `${name} has no ${change[0]}`);
    source = source.replace(...change);
  }
  return runText(v, name, source);
}

// Runs a program and answers its report. `meanwhile` acts once it has been chosen, after
// `chosen`, which is the visitor's usual wait unless given.
async function runText(v, name, source, meanwhile = async () => {}, chosen) {
  // Each run prints its own number, so its report is not taken for the one before it.
  const mark = `run ${++runs}`;
  const file = path.join(out, name);
  fs.writeFileSync(file, `${source}\nprint("${mark}");\n`);
  const before = await v.eval('window.wasmBindings.shown_script()');
  const began = Date.now();
  await v.choose(file, () => v.command('Run script'), chosen);
  await meanwhile();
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

// Waits until the part's script passes `is`, and answers it.
async function script(v, what, is) {
  let text = '';
  for (let t = 0; t < 600; t++) {
    await v.stopped(what);
    text = await v.eval('window.wasmBindings.shown_part_script()');
    if (is(text)) return text;
    await sleep(100);
  }
  await v.shot('script-not-changed');
  throw new Error(`${what}: ${JSON.stringify(text)}, ${await v.eval('window.wasmBindings.shown_script()')}`);
}

// Types a new value into a cell of the values table.
async function size(v, name, value) {
  await v.click(await v.control(`Default ${name}`));
  await v.key('a', 'KeyA', 65, 2);
  await v.type(value);
  await v.key('Enter', 'Enter', 13, 0, '\r');
}

async function inStep(v) {
  const shaft = fs.readFileSync(path.join(SCRIPTS, 'c3-shaft.ts'), 'utf8');
  same((await run(v, 'c3-shaft.ts')).volume_mm3, 47850.32, 'C3 with a 20 mm seat');
  await v.command('Parameters');
  await v.click(await v.control('Expand'));
  await size(v, 'Sketch2.D1', '22');
  const said = await script(v, 'C3 made 22 in the app', text => text.includes('diameter: 22 /* bearing seat */'));
  same(said.startsWith(shaft.replace('diameter: 20', 'diameter: 22')), true, 'the rest of the script is as it was');
  await v.click(await v.control('Back to dock'));
  same((await run(v, 'measure.ts')).volume_mm3, 50403.5, 'C3 with a 22 mm seat');

  await v.command('Part script');
  await v.click(await v.control('Script text'));
  await v.shot('c3-script');
  await v.key('a', 'KeyA', 65, 2);
  const rod = d => `part.start_over(); part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0], diameter: ${d} }] }); part.extrude({ sketch: "previous", depth: 10, flip: false });`;
  await v.type(rod(10));
  await v.click(await v.control('Script Run'));
  await script(v, 'the script edited in its panel', text => text === rod(10));
  same((await run(v, 'measure.ts')).volume_mm3, 785.4, 'the part its edited script makes');
  await v.shot('c3-edited-script');

  await v.load();
  await v.choose(path.join(SCRIPTS, 'c4-plate-by-hand.dwprt'), async () => v.click(await startTile(v, 'Open…')));
  await v.settle(3000);
  same(await v.eval('window.wasmBindings.shown_part_script()'), '', 'the plate drawn by hand has no script');
  await v.command('Save part as script');
  await script(v, 'C4 saved as a script', text => text.includes('size("thickness", 10);'));
  same((await run(v, 'measure.ts')).volume_mm3, 80360.28, 'C4 from its script');
  await v.shot('c4-script');
  await v.command('Parameters');
  await v.click(await v.control('Expand'));
  await size(v, 'thickness', '12');
  await script(v, 'C4 made 12 thick', text => text.includes('size("thickness", 12);'));
  await v.click(await v.control('Back to dock'));
  same((await run(v, 'measure.ts')).volume_mm3, 99286.59, 'C4 12 thick');
  await v.shot('c4-12');
  await v.load();
  await v.click(await startTile(v, 'New part'));
  await v.settle(1500);
}

// Fills the Standard part form and makes the part: `type` is picked unless it is the first.
async function standardPart(v, type) {
  await v.command('Standard part');
  if (type) {
    await v.click(await v.control('Standard part type'));
    await v.click(await v.control(`Standard part ${type}`));
  }
  await v.shot(`standard-part-${type ?? 'form'}`);
  await v.click(await v.control('Place standard part'));
}

// A screw from the form, made longer in the values table, and a splined shaft and its hub
// placed in an assembly. The numbers are the desktop's (crates/soliddraft-app/tests/generators.rs).
async function standardParts(v) {
  await v.load();
  await v.click(await startTile(v, 'New part'));
  await v.settle(1500);
  await standardPart(v);
  await script(v, 'the screw from the form', text => text.includes('size("length", 30'));
  same((await run(v, 'measure.ts')).volume_mm3, 2277.5, 'the M8 x 30 screw');
  await v.shot('screw');
  await v.command('Parameters');
  await v.click(await v.control('Expand'));
  await size(v, 'length', '40');
  await script(v, 'the screw made 40 long', text => text.includes('size("length", 40'));
  await v.click(await v.control('Back to dock'));
  same((await run(v, 'measure.ts')).volume_mm3, 2780.15, 'the M8 x 40 screw');

  await v.load();
  await v.command('New assembly');
  await v.assembly('a new assembly', shown => shown.active);
  for (const [type, name, count] of [
    ['Splined shaft', 'Splined shaft.dwprt', 1],
    ['Splined hub', 'Splined hub.dwprt', 2],
  ]) {
    const file = await v.download(type, () => standardPart(v, type));
    same(path.basename(file), name, `the file of the ${type}`);
    const shown = await v.assembly(type, assembly => assembly.components?.length === count && !assembly.loading);
    check(shown.held.includes(name), `${name} is not held: ${JSON.stringify(shown.held)}`);
  }
  await v.settle(2000);
  await v.shot('splined-pair');
  await v.load();
  await v.click(await startTile(v, 'New part'));
  await v.settle(1500);
}

// The agreed housing made by its script, then with 2 degrees of draft, and its faces checked
// at that and at more. The numbers are the desktop's (crates/soliddraft-app/tests/plastic.rs).
async function mouldedHousing(v) {
  const made = await run(v, 'moulded-housing.ts');
  same(made.volume_mm3, 27591.71, 'the moulded housing');
  same(made.printed, ['26 of 26 sloped faces have 1 degrees'], 'its draft');
  await v.shot('moulded-housing');
  await v.command('Parameters');
  await v.click(await v.control('Expand'));
  await size(v, 'draft', '2');
  await script(v, 'the housing with 2 degrees', text => text.includes('size("draft", 2'));
  await v.click(await v.control('Back to dock'));
  same((await run(v, 'measure.ts')).volume_mm3, 27029.56, 'the housing with 2 degrees');
  await v.command('Draft check');
  await v.settle(1500);
  const shown = async () => JSON.parse(await v.eval('window.wasmBindings.shown_draft_check()') || '{}');
  same(await shown(), { angle: 2, listed: 0, sloped: 26 }, 'the check at the part\'s draft');
  await v.shot('draft-check');
  await v.command('Draft check');
  await v.load();
  await v.click(await startTile(v, 'New part'));
  await v.settle(1500);
}

async function main() {
  browser = await new CanvasBrowser({
    chrome, profile, size: { width: 1400, height: 813 }, url, out, downloads, extra,
  }).connect();
  const v = await browser.visitor();
  step('load the site, new part');
  await v.load();
  check(await v.eval(`typeof window.wasmBindings.shown_script === 'function'`), 'the build has no script export');
  // Before the first job starts the kernel worker: while `lateBy` is set, the page hears
  // the worker that much later, all but its word that a program has started. The messages
  // keep their order, as the browser keeps them.
  await v.eval(`(() => {
    const own = Object.getOwnPropertyDescriptor(Worker.prototype, 'onmessage');
    let due = 0;
    Object.defineProperty(Worker.prototype, 'onmessage', { ...own, set(handler) {
      own.set.call(this, event => {
        const now = Date.now();
        due = Math.max(due, now + (event.data.script_runs === true ? 0 : window.lateBy || 0));
        if (due > now) setTimeout(handler, due - now, event); else handler(event);
      });
    } });
  })()`);
  await v.click(await startTile(v, 'New part'));
  await v.settle(1500);

  const six = await run(v, 'c1-flange.ts');
  same([six.volume_mm3, Math.round(six.mass_g * 10) / 10], [74587.69, 585.5], 'C1 with six holes');
  await v.shot('c1-six');
  const eight = await run(v, 'c1-flange.ts', ['"bolts", 6', '"bolts", 8']);
  same([eight.volume_mm3, eight.printed], [73060.88, ['8 bolt holes']], 'C1 with eight holes');
  await v.settle(1500);
  await v.shot('c1-eight');
  await v.key('z', 'KeyZ', 90, 2);
  await v.settle(1500);
  same((await run(v, 'measure.ts')).volume_mm3, 74587.69, 'C1 after one undo');

  same((await run(v, 'c2-block.ts')).volume_mm3, 210393.22, 'C2 40 high');
  const tall = await run(v, 'c2-block.ts', ['"height", 40', '"height", 50']);
  same([tall.volume_mm3, tall.printed], [263015.61, ['2 bore edges']], 'C2 50 high');
  await v.shot('c2-50');
  await run(v, 'c2-block.ts');
  const pin = await run(v, 'c2-pin.ts');
  same(pin.clashes, [{ bodies: ['Body 1', 'Body 2'], volume_mm3: 360.28 }], 'C2 with the pin');
  await v.shot('c2-pin');

  await inStep(v);
  await standardParts(v);
  await mouldedHousing(v);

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
  // A slow machine: the worker's word that the engine stopped the loop reaches the page two
  // seconds late. The page's backup timer waits for it, so the report still names the line.
  await v.eval('window.lateBy = 2000');
  const slow = await run(v, 'c5-loop.ts');
  await v.eval('window.lateBy = 0');
  same(slow.line, 3, `the late c5-loop.ts: ${JSON.stringify(slow)}: the line`);
  same((await run(v, 'measure.ts')).volume_mm3, 80360.28, 'the plate after five bad scripts');

  const failed = async (name, source, says, meanwhile, chosen, line) => {
    // A failure is told apart from the one before it by its text, so clear that first.
    await run(v, 'measure.ts');
    // Counted from before the script is chosen, so a page it holds is seen.
    await v.eval('window.longestGap = 0');
    const began = Date.now();
    const report = await runText(v, name, source, meanwhile, chosen);
    check(report.failed?.includes(says), `${name}: ${JSON.stringify(report)}`);
    if (line) same(report.line, line, `${source}: the line`);
    return Date.now() - began;
  };
  const deep = (open, close, levels) => `const a = ${open.repeat(levels)}1${close.repeat(levels)};`;
  await failed('deep.ts', deep('(', ')', 2000), 'nested too deeply');
  // The deepest programs that are read do not break the worker either.
  for (const [open, close, levels] of [
    ['(', ')', 250], ['[', ']', 250], ['{ a: ', ' }', 120], ['() => (', ')', 110], ['- ', '', 250], ['1 + ', '', 1000],
    ['0 ? 0 : ', '', 120], ['typeof ', '', 250], ['`${', '}`', 200], ['(() => { return ', '; })()', 58],
  ]) {
    await run(v, 'measure.ts');
    const report = await runText(v, 'near.ts', deep(open, close, levels));
    check(!/asked for more|nested too deeply/.test(report.failed ?? ''), `${open}: ${JSON.stringify(report)}`);
  }
  await failed('rejected.ts', 'for (;;) Promise.reject(1);', '64 MB of memory');
  // A software renderer draws a part about twice a second, so a frame count says nothing.
  // A script that held the page would leave a gap as long as its 5 s limit.
  await v.eval(`(() => {
    let last = performance.now();
    const tick = now => { window.longestGap = Math.max(window.longestGap, now - last); last = now; requestAnimationFrame(tick); };
    window.longestGap = 0;
    requestAnimationFrame(tick);
  })()`);
  // A stop names the line the time went in, the engine's or the page's own.
  for (const [source, line] of [
    ['for (;;) { new Promise(() => { for (;;) {} }); }', 1],
    ['const n = 4294967295;\nconst list = new Array(n);\nlist.sort();', 3],
    ["let n = 0;\nfor (let i = 0; i < 2000; i++) { n += 'a'.repeat(20000000).indexOf('b'); }", 2],
  ]) {
    const took = await failed('endless.ts', source, 'ran for more than 5 seconds', undefined, undefined, line);
    await v.frames();
    const gap = Math.round(await v.eval('window.longestGap'));
    step(`the longest wait for a frame was ${gap} ms`);
    check(took < 25000, `${source}: stopped after ${took} ms`);
    check(gap < 4000, `${source}: the page drew nothing for ${gap} ms`);
  }
  // The message is its own: past its time the script would say that instead. Cancel is
  // clicked once its window is drawn, with no other wait on a frame: at a second or more a
  // frame, such waits alone outlast the script's 5 s.
  await failed('cancelled.ts', 'new Array(4294967295).sort();', 'was cancelled', async () => {
    await v.press(await v.control('Cancel script'));
  }, () => {});
  await v.shot('after-cancel');
  same((await run(v, 'measure.ts')).volume_mm3, 80360.28, 'the plate after the endless scripts');
  check(fs.readFileSync(await save('the plate again')).equals(saved), 'the saved plate changed');
  console.log(`Code mode in the browser: C1 to C5 and the endless scripts pass in ${runs} script runs with the desktop's volumes and mass.`);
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
