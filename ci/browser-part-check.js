// Run through chrome-devtools-axi run after opening the packaged application at /?demo
// in a 1400 x 813 page, on an origin with no earlier sessions: a second load would leave
// the first session's recovery window over the canvas.
//
// Inspect > Precision measures the sample part on a kernel worker of its own, answers in one
// sentence, and then builds each solid step again in the boundary model and in the distance
// field. Catallax's kernel observations once read a clock the browser does not have, so the
// page stopped as soon as this ran. The check clicks Inspect, then Precision, and waits until
// the window has its outcome, read through the read-only `shown_precision` export since the
// canvas has no text. The part must be exact, both models must build every solid step, and
// the page must report no crash. The page must then still take input: Precision again closes
// the window, and a feature tree row selected afterwards draws in Details. A changed
// selection draws its Details button only in a later frame, so the check waits until the
// read-only `shown_options` export reports the row selected and Details drawn, and clicks
// Details once where that frame drew it.
function check(value, message) { if (!value) throw new Error(message); }
// Precision sits after the Measure and Annotate groups on the Inspect tab's strip.
const INSPECT = [164, 52], CHECK = [384, 97], BOSS = [134, 349];

check(await page.eval(() => location.search === '?demo'), 'Open the application at /?demo first');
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
  window.diagnostics = [];
  document.addEventListener('soliddraft-feedback', event => {
    const detail = JSON.parse(event.detail);
    if (detail.type === 'diagnostic') window.diagnostics.push(detail.code);
  });
  return true;
});
const click = ([x, y]) => page.eval(`sdClick(${x}, ${y})`);

await click(INSPECT);
await page.wait(500);
await click(CHECK);
let shown = null;
const measured = said => said && said.solid !== null && said.solid !== undefined;
// The build that is checked is not optimized: measuring takes it a minute or two.
const deadline = Date.now() + 300000;
while (Date.now() < deadline && !measured(shown)) {
  const stopped = await page.eval(() => {
    const status = document.getElementById('status');
    return status.classList.contains('hidden') ? null : status.textContent;
  });
  check(stopped === null, `The page stopped during Precision: ${stopped}`);
  const drawn = await page.eval(() => window.wasmBindings.shown_precision());
  shown = drawn ? JSON.parse(drawn) : null;
  check(!(shown && (shown.error || shown.message)), `Precision could not measure the part: ${shown && (shown.error || shown.message)}`);
  if (!measured(shown)) await page.wait(100);
}
check(measured(shown), `The Precision window drew no outcome: ${JSON.stringify(shown)}`);
check(shown.sentence === 'This part is exact.', `Precision said ${JSON.stringify(shown.sentence)} of the sample part`);
const diagnostics = await page.eval(() => window.diagnostics);
check(!diagnostics.includes('crash'), `The page reported ${diagnostics.join(', ')}`);
check(shown.solid > 0 && shown.confirmed === shown.solid,
  `Precision found both models building ${shown.confirmed} of ${shown.solid} solid steps of the sample part`);

async function until(read, done, what) {
  let value = null;
  for (let i = 0; i < 100; i++) {
    value = await read();
    if (done(value)) return;
    await page.wait(100);
  }
  throw new Error(`After Precision, ${what}: ${JSON.stringify(value)}`);
}
// A pointer move gives the page a frame to update hover and readouts.
const nudge = ([x, y] = [900, 450]) => page.eval(`(() => {
  document.getElementById('soliddraft').dispatchEvent(new PointerEvent('pointermove',
    { clientX: ${x}, clientY: ${y}, bubbles: true, pointerId: 1, pointerType: 'mouse', isPrimary: true }));
  return true;
})()`);
await click(CHECK);
await nudge();
await until(() => page.eval(() => window.wasmBindings.shown_precision()), drawn => drawn === '',
  'the Precision window did not close');
// Waits for a frame whose options bar shows `title` selected and draws Details, logs
// both, and clicks Details once where that frame drew it. A click sent before then lands
// where Details is not drawn yet.
async function openDetails(title, what) {
  let drawn = null;
  for (let i = 0; i < 100; i++) {
    await nudge();
    const options = await page.eval(() => window.wasmBindings.shown_options());
    drawn = options ? JSON.parse(options) : null;
    if (drawn && drawn.selected === title && drawn.details) break;
    await page.wait(100);
  }
  console.log(`${what}: options bar shows ${JSON.stringify(drawn)}`);
  check(drawn && drawn.selected === title && drawn.details, `${what}: ${title} is not selected with Details drawn`);
  await click([Math.round(drawn.details.x), Math.round(drawn.details.y)]);
}
await click(BOSS);
await openDetails('Boss-Extrude3', 'After Precision');
await until(() => page.eval(() => window.wasmBindings.shown_details()),
  drawn => drawn !== '' && JSON.parse(drawn).title === 'Boss-Extrude3', 'Details does not show the selected Boss-Extrude3');
console.log(`Precision passed: ${shown.confirmed} of ${shown.solid} solid steps built both ways`);
