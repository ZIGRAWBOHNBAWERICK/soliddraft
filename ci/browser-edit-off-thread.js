// Run through chrome-devtools-axi run after opening the packaged application at / in a
// 1400 x 813 page, on an origin with no earlier sessions, that also serves the bracket
// part at /fixtures/bracket.dwprt.
//
// Building a part in the browser runs in the kernel worker, not on the page's thread:
// opening the bracket, changing a dimension, Undo and Redo once each held the page for
// 2.7 to 7 s in headless Chrome. The page shows that it is building, with a Cancel that
// returns the part to its last accepted state. In CI this is regression detection, not
// the 250 ms target: that target is measured separately on a Mac's real GPU. A CI runner
// is slower and varies from run to run. A fixed loop scales the 250 ms regression
// budget by how much slower the runner is than the Apple M3. The depth edit, Undo, Redo
// and the edit after Cancel check renderer main-thread CPU and elapsed time in the Chrome
// trace (see check-edit-off-thread-trace.py). Elapsed time gets extra headroom for waits
// that are not page CPU work: a shared runner can take the page's thread away mid-frame.
// Every step still logs elapsed task time. Opening the bracket and Cancel are only
// logged: under software rendering the viewport's pick readback can take up to 0.8 s.
// The check reads the build state through the read-only `shown_build` export,
// which also places the Cancel button, and Details through
// `shown_details`, since the canvas has no text. A cancelled edit's answer still comes
// from the worker; the page drops the builds it carries, as its kernel trace records,
// so the next edit builds from its own.
//
// Each edit also logs the time from Enter until no build is owed, when the edited part
// is usable. Last, Measure, the first command after the edits that needs exact geometry,
// logs the time until it ran and its longest page task. It has no bound, so deferring
// work from the edits cannot hide it, but a page task of 250 ms or more must come
// behind the busy state the page draws while it reads the part.
function check(value, message) { if (!value) throw new Error(message); }
const CLOSE = [109, 184], BASE = [134, 297], DEPTH = [278, 361];
const INSPECT = [164, 52], MEASURE = [40, 97];
const LONG = 250;
// The calibration loop's median on the Apple M3 the 250 ms target was measured on.
const REFERENCE_MS = 60;

check(await page.eval(() => location.pathname === '/' && location.search === ''), 'Open the application at / first');
const size = await page.eval(() => [innerWidth, innerHeight]);
check(size[0] === 1400 && size[1] === 813, `The page is ${size.join(' x ')}; set a 1400 x 813 viewport first`);
await page.wait('#status.hidden', 60000);
await page.eval(() => {
  window.sdClick = (x, y) => {
    const canvas = document.getElementById('soliddraft');
    const at = { clientX: x, clientY: y, bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', isPrimary: true, button: 0 };
    canvas.dispatchEvent(new PointerEvent('pointermove', { ...at, buttons: 0 }));
    canvas.dispatchEvent(new PointerEvent('pointerdown', { ...at, buttons: 1 }));
    return new Promise(resolve => setTimeout(() => {
      canvas.dispatchEvent(new PointerEvent('pointerup', { ...at, buttons: 0 }));
      resolve(true);
    }, 50));
  };
  // File > Open asks for a file through a detached input; answer it with the bracket.
  const click = HTMLInputElement.prototype.click;
  HTMLInputElement.prototype.click = function () {
    if (this.type !== 'file' || !window.sdOpen) return click.call(this);
    const input = this, name = window.sdOpen;
    window.sdOpen = null;
    fetch(`/fixtures/${name}`).then(response => response.arrayBuffer()).then(bytes => {
      const files = new DataTransfer();
      files.items.add(new File([bytes], name));
      input.files = files.files;
      input.dispatchEvent(new Event('change'));
    });
  };
  // Each kernel job's steps on the page, which the page records once this exists.
  window.sdKernelTrace = [];
  window.featureCount = null;
  document.addEventListener('soliddraft-feedback', event => {
    const detail = JSON.parse(event.detail);
    if (detail.type === 'document') window.featureCount = detail.count;
  });
  window.longTasks = [];
  new PerformanceObserver(list => {
    for (const entry of list.getEntries()) window.longTasks.push(Math.round(entry.duration));
  }).observe({ type: 'longtask' });
  const canvas = document.getElementById('soliddraft');
  canvas.focus();
  canvas.dispatchEvent(new PointerEvent('pointermove', { clientX: 900, clientY: 450, bubbles: true, pointerId: 1, pointerType: 'mouse', isPrimary: true }));
  return true;
});
const click = ([x, y]) => page.eval(`sdClick(${x}, ${y})`);
const shown = async name => {
  const drawn = await page.eval(`window.wasmBindings.${name}()`);
  return drawn ? JSON.parse(drawn) : null;
};
async function until(read, done, what, tries = 600) {
  let value = null;
  for (let i = 0; i < tries; i++) {
    value = await read();
    if (done(value)) return value;
    await page.wait(100);
  }
  throw new Error(`${what}: ${JSON.stringify(value)}`);
}
const building = () => shown('shown_build');
const idle = what => until(building, state => state && !state.pending, `${what} did not finish building`);
// The median of five runs of a fixed loop on the page's thread: this runner's speed.
const baseline = await page.eval(() => {
  const times = [];
  for (let run = 0; run < 5; run++) {
    const start = performance.now();
    let x = 0;
    for (let i = 0; i < 2e7; i++) x = (x + i * 7) % 1000003;
    times.push(performance.now() - start + (x < 0 ? 1 : 0));
  }
  return times.sort((a, b) => a - b)[2];
});
const bound = LONG * baseline / REFERENCE_MS;
console.log(`Calibration loop ${baseline.toFixed(1)} ms (${REFERENCE_MS} ms on the M3): regression bound ${Math.round(bound)} ms`);
// Moves the pointer to the side panel. eframe follows the pointer through `mousemove` on
// the document; a `pointermove` alone leaves it where the last click put it.
const pointerToPanel = () => page.eval(() => {
  document.getElementById('soliddraft').dispatchEvent(new MouseEvent('mousemove',
    { clientX: 150, clientY: 450, bubbles: true }));
  return true;
});
// A frame must show the viewport asking for no pick before a timed step starts. A move is
// not assumed to have landed: a frame that still saw the pointer over the viewport reads a
// pick back from the GPU, which software rendering takes most of a second to answer.
async function pointerOff(what) {
  await pointerToPanel();
  await until(building, state => state && state.picking === false,
    `${what}: no frame saw the pointer outside the viewport`, 100);
}
async function window_(what, act, timing = 'wall') {
  if (timing !== 'log') await pointerOff(what);
  // The trace checker reads the same calibrated budget from the after-Cancel mark.
  const start = JSON.stringify(what + ': start');
  const options = timing === 'trace' ? `, { detail: ${bound} }` : '';
  await page.eval(`(() => { window.longTasks = []; performance.mark(${start}${options}); return true; })()`);
  await act();
  await page.eval(`(() => { performance.mark(${JSON.stringify(what + ': end')}); return true; })()`);
  const longest = await page.eval(() => Math.max(0, ...window.longTasks));
  const budget = timing === 'wall' ? `regression bound ${Math.round(bound)} ms`
    : timing === 'trace' ? 'CPU and elapsed time checked in trace' : 'logged, not bounded';
  console.log(`${what}: longest page task ${longest} ms (${budget})`);
  check(timing !== 'wall' || longest < bound, `Regression: ${what} blocked the page for ${longest} ms, over ${Math.round(bound)} ms`);
}
async function depthShown(depth, what) {
  await until(async () => (await shown('shown_details')) || {}, drawn => drawn.title === 'Boss-Extrude1'
    && Object.fromEntries(drawn.rows || []).Depth === `${depth} mm`, `${what}: Details does not show Depth ${depth} mm`);
}
// Whether egui is editing text: it then focuses its browser text input.
const textFocused = () => page.eval(() =>
  document.activeElement instanceof HTMLInputElement && document.activeElement.type === 'text');
// Clicks Depth until it takes the keyboard. The page runs a frame inside the click's
// pointerdown, and egui counts a press held over 0.8 s as a drag, which takes no
// keyboard; one slow frame between the press and the release is enough, and the typed
// value then went to the viewport instead.
async function focusDepth() {
  for (let attempt = 0; attempt < 3; attempt++) {
    await click(DEPTH);
    const focused = await until(textFocused, Boolean, 'Depth did not take the keyboard', 30).catch(() => false);
    if (focused) return;
    console.log(`Depth did not take the keyboard after click ${attempt + 1}; clicking again`);
  }
  throw new Error('Depth did not take the keyboard after three clicks');
}
async function typeDepth(depth) {
  await focusDepth();
  await page.press('Control+a');
  await page.type(String(depth));
  await page.press('Enter');
  return page.eval(() => performance.now());
}
const now = () => page.eval(() => performance.now());
async function usable(what, entered) {
  await idle(what);
  console.log(`${what}: usable ${Math.round((await now()) - entered)} ms after Enter`);
}

await window_('Opening the bracket', async () => {
  await page.eval(() => { window.sdOpen = 'bracket.dwprt'; return true; });
  await page.press('Control+o');
  await until(() => page.eval(() => window.featureCount), count => count === 10, 'The bracket did not open');
  await idle('The opened bracket');
}, 'log');

// The options bar draws Details for a new selection only in a later frame, so the
// pointer moves until a frame shows both, and Details is clicked where it was drawn.
await click(BASE);
const nudge = () => page.eval(() => {
  document.getElementById('soliddraft').dispatchEvent(new PointerEvent('pointermove',
    { clientX: 900, clientY: 450, bubbles: true, pointerId: 1, pointerType: 'mouse', isPrimary: true }));
  return true;
});
const options = await until(async () => {
  await nudge();
  return shown('shown_options');
}, drawn => drawn && drawn.selected === 'Boss-Extrude1' && drawn.details, 'Boss-Extrude1 is not selected with Details drawn');
await click([Math.round(options.details.x), Math.round(options.details.y)]);
await depthShown(10, 'The opened bracket');

let sawBusy = false;
await window_('Changing the base depth to 12 mm', async () => {
  const entered = await typeDepth(12);
  // The opened part already reports a finished build, so wait for the edit's own.
  const state = await until(building, state => state && state.pending, 'The edit drew no busy state', 50);
  sawBusy = Boolean(state.cancel);
  await usable('The depth edit', entered);
  await depthShown(12, 'The depth edit');
}, 'trace');
check(sawBusy, 'The page showed no busy state with a Cancel while the edit built');

await window_('Undo', async () => {
  await page.press('Control+z');
  await until(building, state => state && state.pending, 'Undo started no build', 50).catch(() => null);
  await idle('Undo');
  await depthShown(10, 'Undo');
}, 'trace');

await window_('Redo', async () => {
  await page.press('Control+y');
  await idle('Redo');
  await depthShown(12, 'Redo');
}, 'trace');

await window_('Cancelling a depth edit', async () => {
  const before = await page.eval(() => window.sdKernelTrace.length);
  await typeDepth(14);
  const state = await until(building, state => state && state.pending && state.cancel, 'The edit showed no Cancel', 100);
  await click([state.cancel.x, state.cancel.y]);
  // The screen answers the click at once: the next frames say Cancelling, or the part
  // is already back.
  await until(building, drawn => drawn && (drawn.cancelling || !drawn.pending), 'Cancel changed nothing on screen', 10);
  // Cancel is drawn over the viewport, where the pointer would have the viewport pick
  // under it every frame: a GPU readback that software rendering takes most of a
  // second to answer. The pointer moves to the side panel, as a user's would.
  await pointerToPanel();
  await idle('The cancelled edit');
  await depthShown(12, 'The cancelled edit');
  // The cancelled edit's job is abandoned with its worker, or, if it finished first, the
  // page drops the builds its answer carries. Either way none reach the part.
  const dropped = () => page.eval(`window.sdKernelTrace.slice(${before}).some(step => step.stage === 'page abandoned job' || step.stage === 'page dropped builds')`);
  await until(dropped, Boolean, 'The cancelled edit was neither abandoned nor dropped, or its builds were offered');
  await idle('After the cancelled edit\'s answer');
  await depthShown(12, 'After the cancelled edit\'s answer');
}, 'log');

await window_('Changing the base depth to 16 mm after the cancel', async () => {
  const entered = await typeDepth(16);
  await until(building, state => state && state.pending, 'The edit after the cancel drew no busy state', 50);
  await usable('The edit after the cancel', entered);
  await depthShown(16, 'The edit after the cancel');
}, 'trace');

await click(CLOSE);
await click(INSPECT);
await page.wait(500);
// The busy state may last one frame before the read, so the page notes it each frame.
await page.eval(() => {
  window.longTasks = [];
  window.sawReading = false;
  window.watching = true;
  const watch = () => {
    const drawn = JSON.parse(window.wasmBindings.shown_build() || 'null');
    if (drawn && drawn.reading) window.sawReading = true;
    if (window.watching) requestAnimationFrame(watch);
  };
  requestAnimationFrame(watch);
  return true;
});
const asked = await now();
await click(MEASURE);
// A few frames for the page to take the click and hold Measure while it reads.
await page.wait(300);
await until(building, state => state && !state.pending && !state.reading, 'Measure did not run');
await page.wait(500);
const sawReading = await page.eval(() => { window.watching = false; return window.sawReading; });
const longest = await page.eval(() => Math.max(0, ...window.longTasks));
console.log(`The first exact action, Measure: ran ${Math.round((await now()) - asked)} ms after the click; longest page task ${longest} ms; busy state ${sawReading ? 'drawn' : 'not drawn'}`);
check(longest < LONG || sawReading, `Measure blocked the page for ${longest} ms with no busy state`);
console.log('Edit off the page thread check passed');
