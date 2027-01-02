# Continuous integration

A push to a work branch starts no check; the [merge test](#merge-test) runs on its pull request. `branch-check.yml` runs only by hand, for a branch that has no pull request yet. It checks Rust formatting and Clippy on a GitHub-hosted Ubuntu runner, then builds the desktop app:

```sh
gh workflow run branch-check.yml --ref <branch>
```

## Lane check

`lane.yml` tests only what a branch changed. It runs when started by hand, once the file is on `main`, and uses the file on the named branch:

```sh
gh workflow run lane.yml --ref <branch> \
  -f packages='soliddraft-model soliddraft-app' \
  -f tests=$'-p soliddraft-model --all-features --locked\n-p soliddraft-app --test suite sweep_app:: --all-features --locked' \
  -f gpu=true -f web=true
```

Every input is optional. `packages` runs Clippy on those packages, all targets, warnings denied. `tests` holds `cargo test` arguments, one run per line. `gpu` adds software Vulkan for rendered tests among them. `split` builds the tests of the packages it names once and runs them in eight parts, each its own job, with software Vulkan: use it for a whole crate that takes more than an hour. `web` builds the web app in a job of its own and keeps it as the `web-application` artifact. The job log ends with the failing tests, as does the run summary. It reads the Rust caches that `hosted.yml` saves on `main` and saves none. Each job stops after 60 minutes, and a newer run on the same branch cancels the older one.

## Merge test

`merge.yml` runs on every pull request and every push to `main`. Its last job, `Merge gate`, is the one check a merge needs. [Testing](testing.md) says what it tests and why. It has three jobs: `ci/run lint`; every quick test, shared by two machines, through `ci/merge-tests.py run`; and five journeys in Chrome through `ci/browser-journeys.py`. The tests build without optimisation, which compiles in a third of the time. The Rust caches come from pushes to `main`; after a dependency changes, the first run builds without them and takes longer.

The three jobs run on boat-large while the repository variable `USE_BOAT` is `true`, and on `ubuntu-latest` otherwise. Only runs that `BohnBawerick` started and triggered in this repository reach boat, and a pull request also has to be their own, from a branch of this repository. The gate always runs on GitHub. No health check comes first: if boat does not take jobs, set `USE_BOAT=false` and run again.

To run it locally:

```sh
ci/run lint
python3 ci/merge-tests.py run
```

After `ci/run lint`, the lint job runs Clippy without `--all-targets` and type-checks `soliddraft-app` with its default features. Tests bring in dependencies that can hide an error in what the app is built from.

## Step score

`step-score.yml` scores the STEP files of three public sets with a release build. It runs when started by hand; [step-score.md](step-score.md) has the command. Its lists and script are checked in lint, and no other workflow runs it.

## Hosted CI

`hosted.yml` is the full test. It runs every night on `main`, on pushes to `release/**`, and by hand on any branch, a pull request's included: `gh workflow run hosted.yml --ref <branch>`. It always runs whole, Windows aside: `ci/full-test.py` lists its parts and the jobs of each, and its last job, `Full test gate`, passes when every job of every part passed. The owner's own machines, the Blade pool and bohn-03, take jobs only while the repository variable `USE_LOCAL_RUNNERS` is `true`; otherwise those jobs run on GitHub's. With the switch on, lint uses the Blade pool when its health record is fresh, with GitHub as fallback. Blade jobs remove their build output after completion or cancellation. In a run started by hand, the Catallax adapter, STEP export and Linux archive builds prefer boat-large when `USE_BOAT=true` and published runner health is fresh. The nightly run and pushes to `release/**` never use boat: its hours are limited and they have time. The small minimum-Rust check prefers healthy Blade when boat is unavailable, then falls back to bohn-03 and finally GitHub. Blade uses four Cargo build jobs; bohn-03 retains one. All application scenarios, archive-consuming shards, macOS, Windows and packaging stay on GitHub. All jobs use read-only repository permissions.

Private runners require `github.repository` to be `ZIGRAWBOHNBAWERICK/soliddraft`, and both `github.actor` and `github.triggering_actor` to be `BohnBawerick`. Forks and other users' runs use `ubuntu-latest`. [Boat's public-repository rules](https://docs.boat.dev/ci.md#public-repositories) require both the run author and the user starting it to be allowed, even on reruns. Each consuming job repeats the trust guard. `RUNNER_BLADE_OK_AT` uses the same 15-minute freshness limit and owner checks. The three `blade-sd` runners use a pinned Ubuntu 24.04 job container, with Rust homes and the Cargo target under the job workspace's ignored `target` directory. Before installing packages, each Blade job requires at least 15 GiB free and checks that the canonical workspace is the same bind mount. This keeps Rust caches out of temporary Git fixtures. Only lint, minimum Rust, Catallax adapter and recipe tests, STEP export checks and the Linux archive build may use Blade. The archive pool prefers boat, then healthy Blade, then GitHub. All application scenario lanes and Linux archive consumers use GitHub; the shared Blade pool exceeded the scenario job's 90-minute limit during qualification. Each Blade container also mounts its own workspace at the canonical archive path, so fixture paths match and build output stays on `/__w`. The archive producer sets `CARGO_TARGET_DIR` through that canonical mount, so compiled `CARGO_BIN_EXE` paths also exist on GitHub consumers. Primary checkouts do not persist credentials. Container Git trusts only its mounted checkout and that checkout's `.git` directory, which permits the local archive clone despite host/container ownership differences. Cleanup removes build output, downloaded archives, Rust homes and application helper environments. Archive producers release compiled output before artifact uploads. `blade-disk-*` artifacts and job summaries record peak job disk usage, sampled every ten seconds and at cleanup. The measurement counts the workspace and temporary files once, plus the container's writable layer. Image pruning filters on this job's label and never removes other jobs' images or containers. Setting `USE_BOAT=false` disables boat for normal runs; `USE_LOCAL_RUNNERS` and runner health control the laptop fallback. A manual dispatch with `benchmark_boat=true` can qualify boat separately while the global switch stays off. That dispatch uses the same trust and health guards and a separate concurrency group, so it cannot cancel the normal qualification. A manual dispatch with `benchmark_linux_only=true` runs every Linux part and nothing else. It has a separate concurrency group and cannot be combined with baseline refresh or Windows catch-up. The Linux-only manual run uses a separate `Linux benchmark gate` status. No workflow needs a boat key.

Every night at 23:17 UTC it runs on main. A push to a release branch and a run by hand with `windows_catch_up` add the [Windows](#windows-runs-on-release-branches) parts. When a nightly run ends, `nightly-report.yml` writes a report in its run summary: every failed test, the night it was first red and the merges since the night before that. `gh run list --workflow nightly-report.yml` lists the reports. `python3 ci/nightly-report.py RUN_ID` prints the same report for any nightly run. [macOS on main](#macos-on-main) covers how that run is kept alive.

All builds use a checkout with no submodules. The browser build compiles Catallax into the same `wasm32-unknown-unknown` module as the application. Linux and macOS also drive the rendered Catallax bracket and drawing flows, retaining screenshots and part files as artifacts. No job needs SMLib, Emscripten or a C++ kernel toolchain.

A Linux job exports the bracket as STEP, STL and 3MF and opens the STEP in OpenCASCADE through `ci/check-step.py`, which needs `cadquery-ocp`; see [part export](exchange.md#the-opencascade-check). The application-scenario job also uses this OCP 7.9 check for saved-part exports. Its `iges-export` scenario uses OCP 8 with `ci/check-iges.py` to read the bracket directly without healing, preserving exact analytic surface kinds and checking its deviation certificate. Every `checked_step_export` additionally calls `tools/checks/raw_step.py`'s `valid()` from `.ci-catallax` at the exact adapter pin, using a separate `.ci-ocp8` virtual environment with `cadquery-ocp==8.0.1.1.0`. It checks the binding version and checkout revision, and fails on missing bindings or raw-invalid STEP. The standard and direct no-healing checks retain separate stdout and stderr reports. An `exports` item with `raw_valid: true` also invokes the direct STEP reader, without requesting mass properties.

Run `ci/bootstrap` once to install the repository pre-push hook. It sets `core.hooksPath` to `ci/hooks` in the repository config and needs no sudo or dotfile changes. The hook and hosted lint job both run `ci/run lint`: formatting, clippy with all workspace targets and features, and the Python CI tests. Rust with rustfmt and clippy, and Python 3.11 or newer, must be installed.

`ci/tools` pins cargo-nextest 0.9.148, sccache 0.19.0, the two existing trunk versions, cargo-packager 0.11.8 and syft 1.42.3. `ci/bootstrap --tools PREFIX [TOOL]` installs only under that prefix and defaults to cargo-nextest. Downloaded archives require their pinned SHA-256. The marker also records the installed executable's checksum, which is verified before reuse. This mode does not change hooks or dotfiles. Add `PREFIX/bin` to `PATH` to use the tool.

The pinned-tool action first reuses a verified installation under `RUNNER_TOOL_CACHE`, then restores an actions/cache entry keyed by tool, version, platform and archive checksum. Only a miss downloads, through the pinned public release-asset API with five attempts and exponential backoff for HTTP 429, 5xx and connection errors. Exhaustion names the missing tool and error. A successful installation is cached immediately, even if a later test fails. Cargo-packager publishes no binary assets, so its cached installation comes from a locked source build with three attempts. Tool versions do not change when a release download fails. Trunk receives cached wasm-bindgen 0.2.129 from Cargo.lock and each trunk version's original wasm-opt default, 131 for hosted checks and 123 for release packages, on PATH. The Linux package job also caches and verifies the three AppImage helpers and their runtime, then seeds cargo-packager's helper directory. The runtime is supplied through `LDAI_RUNTIME_FILE` to prevent appimagetool fetching it again. Their upstream continuous releases have no version numbers, so `ci/tools` pins exact asset IDs and SHA-256 values.

Linux and macOS compile the workspace tests once at test optimization level 2. Linux groups the current test binaries by their summed recorded case durations, assigning longer groups to the lightest worker. It uses four workers below 4,800 recorded CPU seconds and eight above that threshold. Each worker receives a native nextest archive containing only its assigned binaries and the full live test listing. The consumer checks that every assigned case exists in its archive. This avoids downloading the complete workspace archive on every worker. Four required Linux shard checks retain their existing names, validate every partition against its live inventory digest, reject missing or duplicate cases, and publish grouped JUnit reports. Two macOS shards reuse their full OS archive and balance individual cases. `ci/balance.py` uses the current runnable tests and the platform's recorded median durations, then supplies exact test filters to nextest. Linux reads `ci/test-durations.json`; macOS reads `ci/test-durations-macos.json`. New or renamed tests get a one-second weight and still run once. Tests run in duration priority order within each shard. Ignored tests stay ignored. The two macOS shards limit contention for the owner's five macOS slots. Each build job runs `cargo test --doc` in a separate step, because nextest does not run documentation tests. Before archiving, nextest must discover at least one test in the archive. An empty shard of a small archive is allowed; a missing, malformed or empty work selection fails before any archive or scenario command runs. The execution jobs require a GPU adapter, set `LP_NUM_THREADS=1` and publish JUnit reports. Their nextest profile has a ten-minute per-test hang guard. It was added after a full healthy 997-test replay whose longest test took 206.668 seconds; it is not a PR speed budget. Linux installs Mesa Vulkan; macOS uses Metal.

Native input tests use `ribbon::click_at` for sketch endpoints and UI controls. `ribbon::pick_at` first waits for a current GPU ID-buffer sample and is only for solid viewport picks. Sketches do not issue those samples, so using it there stalls before the pointer press. The `sketch_diagnostics` triangle regression closes the missing edge with L and two pointer clicks, refreshes diagnostics, undoes and redoes the edge, then saves and reopens. It checks the exact open and closed sketch states and the session-local report reset. Build this target separately with `cargo test -p soliddraft-app --test suite --no-run`; its isolated reproduction keeps the 180-second runtime guard: `timeout 180 cargo test -p soliddraft-app --test suite sketch_diagnostics::feature_checks_refresh_after_native_edits_undo_redo_and_reset_after_reopen -- --exact --nocapture`.

Use `ci/run test-build ARCHIVE`, `ci/run test-doc` and `ci/run test-shard ARCHIVE K/N [METADATA]` for the same commands locally. The optional metadata path records live inventory and selected-case digests for the required result checks. In Hosted CI the build jobs also read the `full-test-plan` artifact, which can name [a few macOS tests](#macos-on-main) to build instead of all. `1/1` runs the full archive. Archives extract into the checkout's `target` folder so CLI tests can find their compiled `CARGO_BIN_EXE` paths. Build and run at the same checkout path. Linux archive producers use `/home/runner/work/soliddraft/soliddraft`, matching the hosted consumers. A boat producer clones the same checkout there before compiling; its local action files stay in the original workspace. This preserves the absolute fixture and executable paths Rust embeds through Cargo. Consumers check their path before running. Compiler cache keys retain absolute paths for the same reason. `--workspace-remap` also keeps source and fixture working directories correct. The web check remains `cargo build -p soliddraft-web --target wasm32-unknown-unknown --locked`.

Only main saves whole-target Rust caches. GitHub-hosted jobs and the small MSRV check on boat download them. Compatible jobs share keys; the cache action also separates compiler versions, host platforms and Cargo environment settings. The adapter, STEP and application jobs, and the GitHub-hosted Linux archive, also use sccache 0.19.0 with GitHub's cache backend, which saves individual compiler outputs on ephemeral boat and GitHub runners. The boat archive skips this cache: its exact-commit repeat went from 8:50 to 8:56 despite rising from 103 to 404 hits. The GitHub archive improved from 19:22 to 14:38. These measurements are attempts 1 and 2 of the [boat qualification](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/42641612152) and [GitHub qualification](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/42641619814). Its namespace includes Cargo.lock and the Catallax manifest pin. Tool binaries have their own versioned cache keys. sccache also hashes compiler identity and compiler options. Only runs of `main` write to it; pull request and branch runs read `main`'s entries and write none (see [Downloads](#downloads) for the shared 10 GB). The cache is optional: installation or server-start failure leaves the compiler unwrapped, and server startup has a 30-second budget. Server communication errors can fall back to local compilation. Each cached compilation job prints sccache hit and miss counts; statistics failures do not fail a build. Its server uses a job-specific socket and stops after statistics are collected, so a later job cannot inherit a previous job's runtime token. The server stays alive through long linker calls to retain the complete hit counts.

Linux and macOS archive producers use the shared compiler cache where measured useful. The cache starts within a 30-second budget and compilation continues without it when unavailable. The macOS archive producer also tries long-range zstd compression before upload. `ci/compact-archive.py` compares SHA-256 hashes of the complete decompressed payloads before replacing a smaller archive. It skips archives below 64 MiB and keeps the original if zstd is missing, compaction fails, the result is larger or the 120-second budget expires. This does not change test binaries, fixtures or case selection.

`plan` and the gate run on GitHub. `ci/select-runner.py` reads `RUNNER_BOAT_OK_AT` and `RUNNER_BOHN03_OK_AT`, maintained by a separate health publisher every five minutes. Missing, malformed, future or at least 15-minute-old timestamps mean unavailable. Boat also requires a run started by hand, with `USE_BOAT=true` or `benchmark_boat`. Only runs started and triggered by BohnBawerick can use private runners. Each consuming job repeats that trust guard independently of that script. The small minimum-Rust Cargo check prefers boat-large, then an online bohn-03, then GitHub. Bohn-03 uses one build worker and leaves this small check cold. A target under its runner tool cache still rebuilt all 291 units in successive checks of 18:01 and 17:50, so that ineffective cache setup was removed. A measured cold adapter run spent 32 minutes compiling and was still testing at 46 minutes, so adapter and full-workspace lint jobs bypass the laptop. Heavy Cargo jobs, Ubuntu archive production, STEP and application jobs prefer boat-large and fall back to GitHub because native NixOS archives are not portable to Ubuntu and bohn-03 has no sudo or Vulkan setup. Archive-consuming shards stay on GitHub to avoid the known boat stalls on the 4 GB test archive. Health is a preflight snapshot; a runner disappearing afterwards still requires a rerun.

Application checks run as a fail-fast-disabled matrix. The proof cell retains release geometry, raw STEP, live-display and pinned-question replay checks. Three scenario cells share all scenarios by `ci/scenario-durations.json`. Every cell builds locally with the compiler cache, so boat downloads no release-binary archive. The gate requires the entire matrix. Evidence artifacts are `application-loop-proof` and `application-loop-1` through `application-loop-3`.

Refresh timing weights with the generator, without editing the generated JSON:

```sh
python3 ci/balance.py record --source RUN_URL --output ci/test-durations.json linux-run-*/shard-*/junit.xml
python3 ci/balance.py record --source RUN_URL --output ci/test-durations-macos.json macos-run-*/shard-*/junit.xml
python3 ci/balance.py record-scenarios --source RUN_URL --output ci/scenario-durations.json application-loop-*/scenario-times.json
```

The scenario recorder accepts the timestamped log from the original sequential application job or the per-scenario wall times written by each matrix cell. In the full test these times only share the work out between machines. The merge test also leaves out what is recorded as slow.

The packaging job retains its SPDX inventory by running the same `syft scan dir:. -o spdx-json` command with cached syft 1.42.3. This removes the SBOM wrapper's per-run release installer; its inventory and the required release artifact stay in place. Clippy keeps the existing target cache. A measured lint run had zero compiler-cache hits, five fixture misses and 243 non-cacheable calls, so lint no longer installs sccache.

The browser job also packages a runnable `web-application` artifact with trunk.
An initial browser open that returns `BRIDGE_NOT_READY` restarts the named journal session and retries once. Other errors retain their failure status, and each browser test script runs once.
`ci/browser-journal.js` runs against that complete application through
`chrome-devtools-axi` and headless Chromium, using real localStorage quota and Web
Locks. It covers a full store, reload, failed retry, redacted report export without
deletion, explicit discard without clearing unrelated data, and successful startup
after space is available. To rerun it locally, serve the packaged app, open its
origin in an isolated `chrome-devtools-axi` session, then run
`chrome-devtools-axi run < ci/browser-journal.js`. The scenario clears that
session's origin storage when seeding each case; never use a profile with user
documents.

`ci/browser-kernel-worker.js` runs the same way, in its own browser session, on the
sample part opened at `/?demo`. Its Chrome offers SwiftShader's WebGPU, as a browser
with no usable GPU does. That adapter refuses a buffer the viewport maps at creation, so
the page draws through WebGL when its WebGPU adapter is a software one; before that,
the check's Extrude step stopped the page.
Each measurement asks for mass properties from the Inspect strip, once with nothing
selected, and ends when the Props pane that this opens draws the kernel worker's volume,
read through the module's read-only `shown_details` export. No task on the page's thread may run 250 ms or more meanwhile.
The plate must draw 108000 mm³. The check then makes the worker fail by starting it again
on a module that is not the application, checks that the page keeps running, and requires
a new worker to measure the plate and flange. It asks for the whole part and replaces it
with a new part before the answer arrives. Two new parts then each get a 60 x 40 x 20 mm
block, whose kernels give them the same body id: the first block draws 48000 mm³ once
measured, and neither block shows a volume before its own measurement. Its clicks go to
fixed points of a 1400 x 813 page, which the web job sets before opening it; a narrower
page folds the menu bar into one Menu button, so the check refuses any other size.
Software rendering can make one frame take longer than any fixed pause, so the check
waits on what the page drew. `shown_details` is empty once a frame draws neither
that pane's rows nor a Details panel. Until the pane is open, the check clicks a feature
tree row only after the options panel, which covers the rows, has closed, and confirms the row by the feature name Details draws. A
changed selection draws its Details button only in a later frame, so after a row click
the check moves the pointer until the read-only `shown_options` export reports the
selection and the Details button drawn, logs both, and clicks Details once where it was
drawn. Each kernel job the page sends, and the worker's receipt, start and reply, go to
a trace the check sets up; a missing answer prints it.

`ci/browser-edit-off-thread.js` runs the same way on `site/parts/bracket.dwprt`, which
the step copies into the page's `fixtures` folder. It opens the bracket through the kernel
worker, changes its depth, undoes, redoes, cancels an edit and edits again. In CI it is
regression detection: it first times a fixed loop on the page's thread and flags the
edits, Undo or Redo when they run longer than 250 ms scaled by how much slower the runner
ran that loop than an Apple M3. Each edit's longest page task is judged by its CPU time and
by its own time, the time it ran or was blocked (on a lock, a worker or the graphics card).
The time it was ready to run while another thread had the processor is the runner's doing
and is left out: `ci/check-edit-off-thread-trace.py record` keeps each context switch of
Chrome's renderers, which says whether a thread was preempted or gave up the processor. A
CPU loop does not calibrate GPU readback waits, so this
is not evidence toward the 250 ms target, which is measured separately on a Mac's real
GPU. Every step logs its absolute time. Opening and Cancel are logged without a bound,
since software rendering's pick readback still holds the page up to 0.8 s there.
Each edit types only once Depth has taken the keyboard: egui reads a press held over
0.8 s as a drag, which one slow frame between the click's press and release causes,
so the check clicks Depth again, at most three times, until it edits.

`ci/browser-part-check.js` runs the same way on the sample part, in its own session and
on its own origin. It clicks Inspect > Precision, which measures the part and then builds
each solid step again in the boundary model and the distance field, both on a kernel worker,
and waits until the Precision window says so, read through the read-only `shown_precision`
export. The part must be exact, both models must build every solid step and the page must report no crash:
Catallax's kernel observations once read a clock the browser does not have, and the page
stopped. The page must then still take input: the window closes, and a feature tree row
selected afterwards draws in Details. A changed selection draws its Details button only
in a later frame, so the check clicks Details once the read-only `shown_options` export
reports the row selected and the button drawn, where that frame drew it.

Every browser script under `ci/` that starts Chrome itself starts it through `ci/chrome.mjs`.
There a keeper process leads the browser's process group and kills it when the check ends in
any way, including a signal, a timeout or a kill, when the browser exits, and after 30
minutes for a check that hangs. A browser that ends while its check still uses it fails the
check.

`ci/browser-preferences.mjs` runs the same application as two visitors, each in a
browser context with its own storage. It starts Chrome itself and sends keys and clicks
through the DevTools protocol, because the canvas takes only trusted input. Visitor A
chooses the SOLIDWORKS preset and hides the grid; both land in A's localStorage under
`soliddraft-settings`, and a reload reads them back. Visitor B starts with empty
storage and the grid shown, and its choice leaves A's alone. The check also fails if
the page sends anything but GET requests for its own files. Its frames land in the
`browser-preferences` artifact. The clicks go to fixed points of a 1400 x 813 page, so a
change to the Preferences window's layout means moving them; the frames show where the
controls went. To rerun it locally, serve the packaged app and run
`node ci/browser-preferences.mjs CHROME URL OUTDIR`.

`ci/browser-ai.mjs` connects Claude and Gemini in the same application. Chrome resolves the
services' names to a stand-in on the machine, so the page's requests, the browser's
preflights and the streamed answers are real and nothing leaves the machine. It takes the
same arguments and finds its controls by name.

After a deliberate Catallax pin change, manually dispatch Hosted CI with `refresh_catallax_views` enabled to run only the three view and drawing baseline generators. This skips adapter tests, workspace tests, scenarios, web builds and packaging. Its gate is named `Baseline refresh gate`, so it cannot supply the required `Merge gate` result for a pull request. Download the `catallax-view-baseline` artifact, review its diff and commit the generated JSON and SVG files. Require a normal run against that committed baseline before merging.

`edit-speed.yml` watches how long a person waits for five ordinary edits. It builds two commits, alternates them on one CPU with one warmup pair and nine measured pairs, and writes the medians to the run summary and the `edit-speed` artifact. It fails when an edit's median click takes a tenth longer and 20 ms more, and lost at least eight of the nine pairs. In 18 earlier runs none rose by more than 3.3 percent. Two release builds take most of an hour, so no merge waits for it. Every night it measures main against the last main that passed, and the nightly report names the edit and the merges in between. By hand it measures a branch against the point where it left main:

```sh
gh workflow run edit-speed.yml --ref <branch>
```

Do that for a change on the rebuild path or a new Catallax pin when speed is the question. A slower edit that is meant is accepted by a run on main with main's own commit as `base`. It no longer compares the answers of the two builds: in 589 runs that found 14 differences, and whether an answer is right is for the tests to say.

The same job writes the CPU model from `lscpu` and a calibration figure above the medians, and keeps both in `host.json`, `lscpu.txt` and `report.json` in the artifact. The figure is the fastest of seven rounds of a fixed pure-Python workload on the pinned CPU, so it uses no SolidDraft or Catallax code. A different Python version moves it, so it is printed with the Python version. Read the results by these rules:

- Take a percent reduction only from pairs in one job.
- A one second verdict names the CPU it was measured on.
- Do not compare runs on different CPUs in milliseconds.

`roadmap.yml` checks that `ROADMAP.md` is a byte-identical copy of Catallax's `ROADMAP.md` on Catallax's default branch. It runs on pull requests and pushes to `main` that touch `ROADMAP.md` or the workflow, once a day and on manual dispatch, so other pull requests never wait on it. A difference fails the job, names the source URL and prints the diff. Change the roadmap in Catallax first, then copy it here.

`packages.yml` provides the shared installer and portable-archive dry run. Hosted CI calls it, and its gate waits for the result. Its `windows` input, off by default and always on in `release.yml`, adds the Windows package, the C runtime check and the Windows files in the release inventory. `packaging/release.py desktop` lists the desktop package cells. `release.yml` calls the same jobs after validating the source. Manual dispatch is a non-publishing dry run. Version tags publish only after a successful Hosted CI push run on the matching release branch at that exact commit; Pages remains disabled behind a repository variable. See [releasing](RELEASING.md) for artifacts, signing secrets, smoke checks and the first-release gate.

The files in `ci/scenarios/` are the application scenarios, and every full test runs all of them. A new one needs no other entry. The `bracket` acceptance scenario runs MCP document commands through the real adapter at Catallax `e4e6df4b2c400481068f35fd08ce7a739a2c3b4a`. Its 32 steps check measured geometry, suffix rebuilds, width editing, undo/redo, save/reopen, drawing generation and checked STEP export. A refused zero-depth edit preserves revision and features. The result records the app checkout revision and kernel pin. The 25 existing steps and their accepted click-budget gaps stay unchanged. The application job also runs its release-geometry, live-display and pinned-verifier checks. Its scenario runner goes on after a failure and fails at the end. The `lattice` and `gyroid` scenarios check each certified STL with an independent oracle named by the step: `ci/check-lattice-stl.py` by default, `ci/check-gyroid-stl.py` for `"kind": "gyroid"`, and `ci/check-graded-stl.py` for `"graded-lattice"` and `"graded-gyroid"`. An unknown kind fails the export. The `graded-fields` scenario also exports each designed state's mass stand-in with `"stand_in": true`; `ci/check-field-moments.py` checks its moments, and those of the `field_mass` tool on a step with `"moments"`, against the V7d design's independent references, and checks the STEP file's envelope and solids, with OpenCASCADE where its binding is installed. A stand-in export with `"replay"` asks the pinned `catallax-verify` the same `catallax-stand-in/1` question for the step's native recipe and requires the same bytes. A scenario's `max_action_work` caps every step's whole work, click and background calls together. Every fresh CLI export runs its whole request, opening and rebuilding the part included, on one allowance, 100,000,000 units by default, and its check records whether the request used more than the 20,000,000-unit target. An export's `max_work` lowers it (`soliddraft export --max-work`), and the runner caps both that request's work and the work a field or stand-in report states; a B-rep report states none, so its request's work is the evidence. A refused export with a `sentinel` must leave that existing destination's bytes unchanged. A step's `checked_step_max_work` does the same for a `checked_step_export`, and its `step_oracle` adds `ci/check-step-oracle.py`, which reads the STEP file directly and ordinarily and checks one valid solid, surface kinds, converged volume, strict material points and, where a step names them, shared rings and holed planes against a design's independent values. Broader packaged edit/reopen checks remain follow-up work.

The pin qualification for Catallax `d7da137395bee11ca839d62012efbf575e90d28f` ran all 85 scenarios on v0.1.4 and on the new pin with `ci/compare-scenario-bundles.py`. All 46 STEP and 33 IGES and STL files were byte-identical, as were every viewport PNG, view and drawing SVG and measurement. The other differences were the run-generated identities, derived revision hashes and background-mesh completion counts listed for v0.1.4 below. The adapter fills Catallax's new optional `overflow` and `corner` fillet fields with `None`, which keeps the recipe defaults; the fillet campaign's new cases do not change any existing scenario's answer.

The v0.1.4 pin qualification passed all 67 scenarios on both v0.1.3 and v0.1.4. Of 72 recorded STEP files, 70 were byte-identical. Only `skew-corner-fillet/commands/0004/part.step` and `skew-corner-fillet/commands-1/0004/part.step`, at radii 1 and 0.5 mm, changed. They use a rational `(0, 0.8, 0.6)` spherical frame instead of the legacy diagonal, changing the UV trim representation and entity numbering without changing the spheres or their trims in model space. This matches [Catallax's rational spherical-frame export repair](https://github.com/BohnBawerick/catallax/pull/309). Both exports still pass the existing raw-validity, surface-kind, volume and material-point oracles. No scenario expectations, tolerances or work limits changed.

Other comparison differences were run-generated configuration and assembly-source identities, their derived revision hashes and asynchronous background-mesh completion counts. The comparison found no differences in native recipe questions, geometry measurements, viewport PNGs or SVGs after the existing pin, UUID and bundle-path normalization.

The `sphere-revolve`, `torus-revolve` and `rod-cut-28deg` scenarios cover small curved solids, drawing generation, save/reopen and independently checked STEP exports. The native HTTP regressions also check each sphere and torus view's full projected width and height after scale. Automatic screen drawing views use a chord of 0.02 percent of the body diagonal, with a 1 mm minimum diagonal. Fitted-body previews retain their existing 0.02 mm chord. Screen views use the viewport's 15-degree normal-angle target, while certified drawing exports keep the 2-degree target. Explicit chord tolerances retain their requested accuracy.

`cargo test -p soliddraft-app --test suite viewport_silhouette::` exercises the native viewport on a
wgpu adapter. It captures the cylinder, torus and filleted loft before and after orbit in
`target/viewport-acceptance/silhouette-*/`. The test checks that orbit makes no model or
display-mesh request and does not rebuild the CPU silhouette inputs. It also compares
shaded frames with and without contours after removing topological edge strokes.

The `measure` acceptance scenario checks picked edge length and face area, tracked checks, upstream edits, stale sources, undo, reopen and a checked STEP export; `measure_panel` drives the same path through a real viewport pick in each interactive job. The `measure-pairs` scenario extends it to midpoints, edge and face pairs, tracked pairs, a fillet that removes one end, and stale and current reopen; `measure_panel` and `measure_guides` drive the hovered midpoint, the pair, Track this and the sketch guide through the real window.

The `mate-distance` acceptance scenario builds two parts, mates them through the MCP commands, drives the distance from a typed value, edits a part, updates, reopens and refuses a dangling reference, comparing the whole accepted state across every refusal. `mate_panel` makes the same mate in the window with real picks.

Run CI tooling checks with `python3 -m unittest discover -s ci -p 'test_*.py'`. The lint job runs this suite.

## Disk space on GitHub-hosted Linux

Every job that builds the workspace starts with `.github/actions/runner-disk`. On a GitHub-hosted
Linux machine it removes the Android, .NET, Swift and Haskell tools and CodeQL, which these jobs
never use, and sets `SOLIDDRAFT_SCRATCH` to the second disk when the machine has one with more
room. It removes nothing on our own machines. It prints `df` before and after removing, and again
when the job ends. The Linux test build also prints the free space after compiling and after each
archive, so that growth shows before a job fails.

That build writes some 400 test programs and then packs them into archives beside them. It
strips their symbol tables, which were a quarter of each program. A failing test still names its
file and line.

## Downloads

No check depends on a server answering at every run. Every file the checks take from a server
goes through `ci/fetch.py`, which keeps it in a cache under its pinned hash, asks a failing
server again for a few minutes, checks the hash at each use and, when all that fails, says
"could not download" and names the server. A set of files is pinned by SHA-256 in
`ci/downloads.json` (the NIST analyzer, rustup-init, the OpenCASCADE Python wheels, Blender and
the glTF validator) or by a
lockfile under `ci/npm` (the browser tools, Playwright). The `.github/actions/download`
action keeps each set in the Actions cache under a key made of that set's own files, so its
server is asked only when a pin of the set changes or the copy is gone;
pip and npm then install from that cache without their index. Pinned tools in `ci/tools` use
the same download code, and their installed binaries are cached as before. The QIF schema is
kept in the repository.

A pinned file may list `mirrors` beside its `url`. They are tried in order when a source
refuses or fails, and the pinned SHA-256 judges what each sends, so a mirror cannot change
what runs. Blender lists mirrors from the list on [mirror.blender.org](https://mirror.blender.org/).

All of the repository's Actions caches share 10 GB, and GitHub drops the least recently used
first. So only runs of `main` add build outputs, both the `rust-cache` directories and
`sccache`'s one entry per compiled crate. Other runs read them. Pinned downloads and tools
are saved by any run, and a pull request or branch also reads `main`'s copies.

To move a pin, change the URL, any mirrors and the SHA-256 in `ci/downloads.json`. A wheel set must hold the
whole closure of its package; `pip install` without an index fails when one is missing. For
npm, edit `package.json` and run `npm install --package-lock-only` beside it.

Not through `ci/fetch.py`, because a tool of its own pins and checks them: crates
(`Cargo.lock` checksums), Rust toolchains (rustup, with its own retries), Ubuntu packages
(apt's signed indexes) and the job container image (pinned by digest). The browser tests
use the runner's Chrome.

`rust-toolchain.toml` names the one Rust version for every workflow, a local release and a checkout,
so a lint gives the same answer on every machine. `ci/install-rust-toolchain.py` installs it where it
is missing. To move to a newer Rust, change it there and fix what the new clippy finds in the same
pull request. The minimum-version job alone names another version, `1.88`. A test compares the pin and
the highest `rust-version` the workspace declares with every package in `Cargo.lock`, so a dependency
that needs a newer Rust fails it until the workspace crate using it declares the same.

## Hosted manufacturing information checks

The `step-opencascade` job compares OpenCASCADE's PMI readback with the fixture expectations. It checks the original P1 bracket, the new-kinds plate and the countersunk-hole plate on export and re-export. It also checks the P1 saved views and the received and patched STEP files. For saved views it checks projection, orientation and window, plus the name and resolved face of each displayed callout. OpenCASCADE reads the P1 bore finish through its graphical callout. The expectations list fields the reader cannot transfer. See [the OpenCASCADE checker](../ci/check-step-pmi.py).

The same job compares the received and patched P1 files record by record. It checks the changed flatness value, the retained records and a byte-identical no-edit copy. It also reads the P1 3D PDF and its U3D stream to check the mesh, saved views, callout visibility, leader endpoints and Acrobat compatibility fields. Interactive rotation and view switching require a reader. See [the STEP patch checker](../ci/check-step-patch.py) and [the 3D PDF checker](../ci/check-pdf3d.py).

The job also writes the P1 bracket's inspection requirements through `export_qif`. xmllint validates the file against the QIF 3.0 schema, kept unchanged in `crates/soliddraft-exchange/tests/qif-3.0`. The same script reads each requirement back against the inspection CSV: its faces, values, limits and datum order. See [the QIF checker](../crates/soliddraft-exchange/tests/check-qif.py).

The `step-nist` job checks the exported STEP files with the NIST STEP File Analyzer. The gate fails on any finding SFA reports (its reader's errors and warnings, and the messages on its error channel) and compares entity data and item names with the fixture expectations. It gives SFA the options file as the fixed relative name `options.dat` and fails unless SFA says it read it, because `sfa-cl.exe` silently drops an options path that holds letters of one of its command words, such as "vi". Those results cover the syntax and readback checks, with no claim of strict AP242 rule conformance. The job keeps a reading for each file in the `sfa-readings` artifact. See [the NIST checker](../ci/check-step-sfa.py).

## Windows runs on release branches

Windows runs on GitHub-hosted runners, which cost paid minutes, so only release work runs it. A push to a `release/` branch runs `test-windows` and the Windows package with every other part, and `release.yml` always builds the Windows packages, so dry runs and tags publish them. The merge test and the nightly run skip Windows. A Windows-only fault can therefore land on `main` unnoticed until the next release branch or catch-up run.

The [NIST readback check](#hosted-manufacturing-information-checks) belongs to the `step-opencascade` part and runs on `windows-latest` without building anything. Its installer takes SFA from the pinned NIST commit through [the download cache](#downloads) and installs the IFCsvr toolkit without a window. Windows Server enables data execution prevention (DEP) for every program. DEP rejects the exception handlers in the reader's in-memory COM extension, causing `sfa-cl.exe` to exit at "Connecting to IFCsvr" with 0xE06D7363. The install step uses `Set-ProcessMitigation` to turn DEP off for `sfa-cl.exe` only. The hosted runner has no Excel, so the check uses the entity CSVs and the syntax checker. `sfa-cl.exe` closes every running Excel instance before reading a file, so the check refuses to run while Excel is open. Never run it on a desktop in use.

To test Windows outside a release branch, dispatch Hosted CI manually with `windows_catch_up` on. The run is the full test with both Windows parts.

`test-windows` runs as four shards. Each shard builds the workspace tests and runs its nextest partition, and the first shard also runs the documentation tests. A single `cargo test --workspace` job ran past GitHub's six-hour job limit at 0.11.1, so the work is split. Each shard builds for itself rather than sharing a test archive as Linux and macOS do, because the archive scripts have not run on Windows. Windows renders on Direct3D 12's software adapter, which takes some rendered app tests past ten minutes, so its per-test hang guard is 30 minutes; Linux and macOS keep ten.

## Files under ci/

Add a TOML fragment under `ci/ownership/` when adding a Rust ownership area. Keep related paths in the same area, and run `python3 ci/check-ownership.py` to check imports and path ownership.

For a Chromium check that uses the standard demo setup, add a JSON entry under `ci/browser-checks/`. The web job runs these entries in filename order. Checks with their own fixture generation, browser setup or artifact uploads still use explicit workflow steps.

The import-fields and feature-regression checks wait for the Command Palette's browser text focus and the intended first result before pressing Enter. They verify the dispatched command through `soliddraft-feedback`, then wait for the expected document, pane, or other app state before continuing. A timeout reports the last observed state instead of repeating the input.

This page does not list every script. A script says at its top what it is for, and `ci/test_workflows.py` fails when a `ci/browser-*` script is started by no job. These run only by hand: `ci/cargo-cache.sh`, `ci/check-unchanged-tests.py`, `ci/compare-scenario-bundles.py`, `ci/public-items.py` and `ci/refactor_baseline.py`.

`ci/known-over-budget.json` holds the clicks that are known to take too long. The scenario runner reads it, and `packaging/release.py` reads it for the release notes.

The versioned `release_limitations` records disclose measured strict timing failures and export timeouts in release notes. They do not add scenario exemptions or change budgets, work caps or recorded timing baselines. The scenario runner reads the existing `steps` entries separately.

## Superseded runs

A new Branch check run cancels the older one for that branch. Each work branch has its own concurrency group.

A new push to a pull request cancels its older merge test, queued runs included. Runs on `main` each finish. The nightly run of Hosted CI has a group of its own. Release branch runs each use their own run id and never cancel one another. Manual runs use the pushed ref, and the benchmark input suffixes keep benchmark runs separate from normal runs. `ci/test_workflows.py`, run in the lint job, checks these groups and cancellation settings, including a pull request from a branch called `main`. Other workflows retain independent main runs.

## macOS on main

The nightly run is main's daily macOS run, and a release branch's push run, which every tag needs, is the macOS run before a release. Neither holds up a batch: pull requests never require a macOS job, and nothing waits for a run on main.

Two things cancelled macOS jobs on main. A push cancels the older run in main's group, and a full run takes about two hours, longer than the time between two batches, so the nightly run has its own group. GitHub also cancels a job that no hosted runner takes for some time, between a quarter and half an hour when last measured, often a macOS arm64 job. `runner-retry.yml` then asks for the run's failed jobs again, at most twice; GitHub keeps every attempt. It does this for any such job of the nightly run, and for a release branch only when no job ran and failed. It is the one workflow with a write permission (`actions: write`).

To run only some tests on the macOS runners:

```sh
gh workflow run hosted.yml --ref <branch> -f macos_tests='soliddraft-app sweep_app app_tools'
```

The value is a package and, optionally, its test targets. The run builds and tests only those, in its own concurrency group, and its gate is named `Named macOS tests gate` so it never counts as a merge gate.

## Reliability tests

Four property-test files use `proptest` as a dev-dependency. Each runs a fixed number of cases from a fixed seed by default, so a failure reproduces, and prints the failing input and does not write regression files. To search further, set `PROPTEST_CASES` and `PROPTEST_RNG_SEED`, for example `PROPTEST_CASES=2000 PROPTEST_RNG_SEED=7 cargo test -p soliddraft-app --test suite command_fuzz::`. A failure found that way becomes a named test beside the fix.

| File | Input fuzzed | Properties |
|---|---|---|
| `crates/soliddraft-assistant/tests/protocol_fuzz.rs` | The MCP server's JSON-RPC layer, the schema check, the stdio line loop and the HTTP endpoint: arbitrary JSON, text, ids, batches, nesting, non-UTF-8 lines, oversized lines, malformed requests, lying `Content-Length` | No panic; every request gets a well-formed reply that names an error when the input was bad; the server answers the next message; no error echoes the input back whole |
| `crates/soliddraft-app/tests/command_fuzz.rs` | Every tool of the command layer, over MCP and as the assistant, with arguments built from each tool's schema and then bent: wrong types, missing and extra fields, extreme numbers, odd and long names, unknown tools, repeated calls | No panic and no case over ten minutes; a refusal is typed and changes nothing (revision, features, undo stack, rollback bar); the part still saves and reopens as the same revision; the assistant cannot apply unasked |
| `crates/soliddraft-cli/tests/recipe_fuzz.rs` | The corpus recipes `soliddraft replay`, `view` and `draw` take, with numbers made extreme, values retyped, keys and steps deleted, duplicated, swapped and repeated | No panic and no replay over ten minutes; a refusal is typed; a replay that succeeds returns bodies the kernel proved valid |
| `crates/soliddraft-cli/tests/fuzz_arguments.rs` | The `soliddraft` binary on generated arguments for every subcommand, over good, empty, damaged, missing and folder-shaped files | Ends within ten minutes with status 0, 1 or 2; says why when it fails; keeps the fixtures in place. `asm generate`, `asm bench`, `screenshot`, `key` and `mcp --http` are left out: their sizes are the caller's choice, or they need the machine |

`crates/soliddraft-cli/tests/kernel_abort.rs` holds the isolated reproductions of a known Catallax abort (a plane origin a hair off zero overflows the stack of the main thread, in about 20 s). They are ignored until the pinned Catallax revision bounds that recursion (the Catallax fix is in progress); run them with `-- --ignored`. A green `recipe_fuzz` or `command_fuzz` run does not cover those inputs, nor lengths over 100 m (refused before the kernel), nor a mutated bracket; each exclusion is stated in the generator's doc comment and comes out with the `#[ignore]` lines. `recipe_fuzz` and `command_fuzz` keep nonzero numbers smaller than 0.01 out of their inputs for the same reason.

`crates/soliddraft-cli/tests/damaged_files.rs` opens truncated, corrupted and wrong-version variants of a part, an assembly and a drawing through the libraries, the application's open functions and the binary's reading and writing commands. Each must be refused with a typed error of the right kind (damage, or a version or kind this build does not read) and a message, and the file's bytes, hash and folder must be unchanged afterwards. `soliddraft doc info`, `doc refs`, `doc where-used`, `doc migrate` and `asm insert` of a part read the manifest alone, so they report a file whose manifest reads even when the truth entry is damaged; opening it is what refuses.

`FUZZ_TRACE=1 cargo test ... -- --nocapture` prints each command-line run's exit status and arguments, and each tool call's outcome in `command_fuzz`.

The `countersink` acceptance scenario extends its original seven steps with a boss beside the countersinks, a third hole and diameter edit, face-name checks, save/reopen and fresh-process checked STEP export. Its last step requires the typed refusal for a countersink that truly meets the boss wall and verifies unchanged geometry. Volume and bounds expectations come from the V8 merge B test design.

The `assembly` acceptance scenario checks separate part and assembly undo, a floating
component at the origin, in-session freshness, transactional Update, failure retention
and reopen from accepted display copies through MCP at the current Catallax pin.

The `assembly-200` scenario builds the 201-part test assembly and works it in both subassembly
modes. `ci/assembly-200.py` writes it, with every expected pose from the closed form of the
mechanism; change the script, not the JSON, and run it again. `ci/test_scenarios.py` fails when
the two differ.

The `subassembly-form` scenario runs the V6 batch 1 design's manifest: a base and three
placements of one pin, mated and driven, formed into `modules/pack.dwasm` with every pose,
reference, mate id and freedom checked against hand-derived values, then saved and both
files reopened, with Form's undo and redo and the typed `cycle` refusal of placing the root
in its own sub-assembly, the two-file Update (a part edit, the root's Update that leaves it
to the sub-assembly, the sub-assembly's Update and save, then the root's), and the reopened
root's value driving the nested parts through overrides the root keeps. `subassembly_panel`
forms, picks, updates, drives and moves the free nested part through the real window in each
interactive job.
`crates/soliddraft-assembly/tests/subassembly_form.rs` and
`crates/soliddraft-app/tests/subassembly_form.rs` compare file bytes and package contents
the runner cannot.

## Configuration acceptance

`ci/scenarios/configurations.json` checks three width variants against hand-derived volume, area, centroid and bounds, then checks exact geometry identity across undo, redo, switches and reopens. Two checked STEP exports must match the selected variant. The scenario records click timings. S13 checks zero-depth refusal by setting the depth-only `flange_d` global to zero, and a valid row whose cut would empty the body. Zero width is now rejected earlier by sketch-length validation, so it cannot serve as the depth-only witness. Activation must preserve the previous variant; switching and repairing that row then prove recovery. Model cases M1-M9 cover old files, display meshes, inheritance, write targets, rename, row validation, undo and damaged truth. Command fuzzing includes configuration edits and switches.

`ci/scenarios/configuration-grid-csv.json` and `-xlsx.json` run one journey per format against an independent fixture and hand-derived geometry: preview, Cancel, Apply, undo, redo, both exports, a fresh process, checked STEP and every row. `ci/scenarios/configuration-title.json` binds a drawing title and proves it follows the accepted source through part switches, undo, a fresh process and a part changed on disk. `ci/configuration-grid-fixtures.py` is the test designer's generator, and `ci/check-configuration-grid.py` decodes exported CSV, workbook cells and SVG text with Python's standard library alone. The `configuration_grid` test drives the window and covers file refusals and preview tokens.

A scenario's `setup` runs check scripts before the first step, and a step's `helpers` run them after it. A step with `fresh_process` first closes the application and starts another, whose evidence goes to `commands-N`.

The application-loop job also runs `release_geometry` against the release binary's kernel pin. It checks build, display, edit, undo/redo, save and reopen for crossing-cylinder loops, coaxial curved rims, concave pocket corners, fillets over earlier fillets at smaller and equal radii, through-hole mouths, blind-hole floors, through-bore shells and nonconvex shells. Each stage records the displayed body's volume, face and edge counts and persistent face names. The edit must move the volume the way its case expects. Undo must restore the built counts and names exactly and its volume within 1e-6 mm³, redo must match the edit, and reopen must match the saved part. A test runs the loop with an edit that changes nothing and requires that check to fail. All 24 STEP files must open directly as raw-valid solids under the pinned Catallax reader and OCP 8. Tangent-shadow equality and equal-cylinder crossing poles must return typed refusals and preserve the part. Evidence stays in the application-loop-proof artifact's `release-geometry` directory. The existing `skew-corner-fillet` scenario and `fillet_corner_names` tests retain the V8 H geometry and persistent-reference checks.
