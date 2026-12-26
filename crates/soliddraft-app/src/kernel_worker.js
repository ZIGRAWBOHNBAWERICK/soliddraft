// The browser's kernel worker. The first job starts it, and it instantiates the page's
// own compiled WebAssembly module with a memory of its own. Jobs wait in the queue
// meanwhile.
//
// Jobs arrive as { id, slot, header, part }. A checked build posts { id, early } with its
// rebuilt part before its answer, so the page can mesh a GPU preview meanwhile. A newer
// job for the same slot replaces one that has not started: the worker answers the
// replaced job { id, superseded: true }.
// A job that traps the module ends the worker. It answers { id, fatal } first, and the
// page starts a new worker for its next job. A worker that cannot load the page's module
// posts { unloaded } and ends.

let glue = null;
let offerBuilds = true;
let queue = [];
let draining = false;
let dead = false;

// A browser check that follows its jobs asks for these notes with { trace: true }.
function trace(job, stage) {
  if (job.trace) self.postMessage({ trace: { stage, id: job.id, at: Date.now() } });
}

// Says why the worker cannot go on, and ends it.
function quit(why) {
  dead = true;
  self.postMessage(why);
  self.close();
}

self.onmessage = async (event) => {
  const message = event.data;
  if (message.init) {
    let module;
    try {
      module = await import(message.init.glue);
    } catch (error) {
      // The glue's address holds a hash of its bytes, so the worker runs the page's own
      // build or none: a page left open over an update finds the file gone.
      quit({ unloaded: String(error) });
      return;
    }
    try {
      await module.default({ module_or_path: message.init.module });
    } catch (error) {
      quit({ fatal: String(error) });
      return;
    }
    offerBuilds = message.init.handOver;
    glue = module;
    self.postMessage({ ready: true });
    schedule();
    return;
  }
  trace(message, `worker received; ${glue ? 'ready' : 'starting'}, ${draining ? 'busy' : 'idle'}, ${dead ? 'dead' : 'alive'}, ${queue.length} queued`);
  queue.push(message);
  schedule();
};

function schedule() {
  if (glue && !draining && !dead && queue.length) {
    draining = true;
    // Let every message already posted arrive first, so a superseded job never starts.
    setTimeout(drain, 0);
  }
}

// Runs one job, then yields so messages posted meanwhile can replace the rest.
function drain() {
  const newest = new Map();
  for (const job of queue) newest.set(job.slot, job.id);
  const kept = [];
  for (const job of queue) {
    if (newest.get(job.slot) === job.id) kept.push(job);
    else self.postMessage({ id: job.id, superseded: true });
  }
  const job = kept.shift();
  queue = kept;
  trace(job, 'worker started');
  let answer;
  try {
    answer = glue.kernel_worker_run(job.header, job.part, job.id);
  } catch (error) {
    dead = true;
    self.postMessage({ id: job.id, fatal: String(error) });
    for (const waiting of queue) self.postMessage({ id: waiting.id, fatal: 'the kernel worker stopped' });
    self.close();
    return;
  }
  trace(job, 'worker replied');
  // The builds made for this job travel with its answer, for the page's own kernel.
  let hand_over = null;
  if (offerBuilds) {
    try {
      hand_over = glue.kernel_worker_hand_over();
    } catch (error) {
      hand_over = null;
    }
  }
  if (hand_over && hand_over.length) {
    self.postMessage({ id: job.id, answer, hand_over }, [hand_over.buffer]);
  } else {
    self.postMessage({ id: job.id, answer });
  }
  draining = false;
  schedule();
}
