# Continuous integration

Pushes to branches other than `main` and `release/**` run `branch-check.yml` on a GitHub-hosted Ubuntu runner. It checks Rust formatting and Clippy, then builds the desktop app.

## Lane check

`lane.yml` tests only what a branch changed. It runs when started by hand, once the file is on `main`, and uses the file on the named branch:

```sh
gh workflow run lane.yml --ref <branch> \
  -f packages='soliddraft-model soliddraft-app' \
  -f tests=$'-p soliddraft-model --all-features --locked\n-p soliddraft-app --test suite sweep_app:: --all-features --locked' \
  -f gpu=true -f web=true
```

Every input is optional. `packages` runs Clippy on those packages, all targets, warnings denied. `tests` holds `cargo test` arguments, one run per line. `gpu` adds software Vulkan for rendered tests. `web` builds the web app in a second job and keeps it as the `web-application` artifact. The job log ends with the failing tests, as does the run summary. It reads the Rust caches that `hosted.yml` saves on `main` and saves none. Each job stops after 60 minutes, and a newer run on the same branch cancels the older one.

## Merge test

`merge.yml` runs on every pull request and every push to `main`. Its last job, `Merge gate`, is the one check a merge needs. [Testing](testing.md) says what it tests and why. It has three jobs: `ci/run lint`; every quick test, shared by two machines, through `ci/merge-tests.py run`; and five journeys in Chrome through `ci/browser-journeys.py`. The tests build without optimisation, which compiles in a third of the time. The Rust caches come from pushes to `main`; after a dependency changes, the first run builds without them and takes longer.

To run it locally:

```sh
ci/run lint
python3 ci/merge-tests.py run
```

## Step score

`step-score.yml` scores the STEP files of three public sets with a release build. It runs when started by hand; [step-score.md](step-score.md) has the command. Its lists and script are checked in lint, and no other workflow runs it.

## Hosted CI

`hosted.yml` is the full test. It runs every night on `main`, on pushes to `release/**`, and by hand on any branch, a pull request's included: `gh workflow run hosted.yml --ref <branch>`. Selection and its gate, `Full test gate`, run on GitHub. Lint uses the Blade pool when its health record is fresh, with GitHub as fallback. Blade jobs remove their build output after completion or cancellation. The Catallax adapter, STEP export and Linux archive builds prefer boat-large when `USE_BOAT=true` and published runner health is fresh. The small minimum-Rust check prefers healthy Blade when boat is unavailable, then falls back to bohn-03 and finally GitHub. Blade uses four Cargo build jobs; bohn-03 retains one. All application scenarios, archive-consuming shards, macOS, Windows and packaging stay on GitHub. All jobs use read-only repository permissions.

Private runners require `github.repository` to be `ZIGRAWBOHNBAWERICK/soliddraft`, and both `github.actor` and `github.triggering_actor` to be `BohnBawerick`. Pull requests must also come from that repository and have `BohnBawerick` as their author. Forks, Dependabot, other authors and other users' reruns use `ubuntu-latest`. [Boat's public-repository rules](https://docs.boat.dev/ci.md#public-repositories) require both the run author and the user starting it to be allowed, even on reruns. Each consuming job repeats the trust guard. `RUNNER_BLADE_OK_AT` uses the same 15-minute freshness limit and owner checks. The three `blade-sd` runners use a pinned Ubuntu 24.04 job container, with Rust homes and the Cargo target under the job workspace's ignored `target` directory. Before installing packages, each Blade job requires at least 15 GiB free and checks that the canonical workspace is the same bind mount. This keeps Rust caches out of temporary Git fixtures. Only lint, minimum Rust, Catallax adapter and recipe tests, STEP export checks and the Linux archive build may use Blade. The archive pool prefers boat, then healthy Blade, then GitHub. All application scenario lanes and Linux archive consumers use GitHub; the shared Blade pool exceeded the scenario job's 90-minute limit during qualification. Each Blade container also mounts its own workspace at the canonical archive path, so fixture paths match and build output stays on `/__w`. The archive producer sets `CARGO_TARGET_DIR` through that canonical mount, so compiled `CARGO_BIN_EXE` paths also exist on GitHub consumers. Primary checkouts do not persist credentials. Container Git trusts only its mounted checkout and that checkout's `.git` directory, which permits the local archive clone despite host/container ownership differences. Cleanup removes build output, downloaded archives, Rust homes and application helper environments. Archive producers release compiled output before artifact uploads. `blade-disk-*` artifacts and job summaries record peak job disk usage, sampled every ten seconds and at cleanup. The measurement counts the workspace and temporary files once, plus the container's writable layer. Image pruning filters on this job's label and never removes other jobs' images or containers. Setting `USE_BOAT=false` disables boat for normal runs; runner health still controls the laptop fallback. A manual dispatch with `benchmark_boat=true` can qualify boat separately while the global switch stays off. That dispatch uses the same trust and health guards and a separate concurrency group, so it cannot cancel the normal qualification. A manual dispatch with `benchmark_linux_only=true` runs every Linux unit with full workspace coverage for comparison with Linux-only runs. It has a separate concurrency group and cannot be combined with baseline refresh or Windows catch-up. Automatic qualifications and default manual runs retain their existing coverage. The Linux-only manual run uses a separate `Linux benchmark gate` status. No workflow needs a boat key.

No pull request starts this workflow any more, so its runs select every unit, Windows aside. The rules for a pull request's difference, below, are still in the selector and its tests. They will be removed. The selector uses Cargo metadata, including optional, test and target dependencies, and keeps base-manifest dependencies for renamed or deleted code. Pull requests omit macOS workspace tests, the rendered bracket and the macOS package cell after the accepted and candidate selections are combined; Linux and Windows selection stays unchanged. Platform source, manifests, lockfiles, toolchains, packaging and GPU-backend edits still select macOS on main pushes under the rules below. PR package validation requires the complete Linux/browser artifact set without a macOS disk image; release validation still requires that image. Release-branch pushes run every hosted and packaging unit, Windows included. Normal manual dispatch runs all of them except [Windows](#windows-runs-on-release-branches). Main pushes with non-CI changes run all Linux units as a selection audit. At 23:17 UTC each night, Hosted CI runs every Linux, macOS and packaging unit on main, with full workspace archives, documentation tests and all application scenarios. The nightly run skips Windows. When it ends, `nightly-report.yml` keeps one issue, "The full test fails on main". Each red night rewrites it with every failed test, the night it was first red and the merges since the night before that; a green night closes it. `python3 ci/nightly-report.py RUN_ID` prints the same report for any nightly run. Scheduled runs use the normal gate and do not depend on a changed-file diff. [macOS on main](#macos-on-main) covers how that run is kept alive. In a mixed change, a file under `ci/` also selects the jobs that read it, listed under [CI file consumers](#ci-file-consumers). Workflow edits in a mixed change and unknown paths broaden to all units. Both the base and candidate selection rules apply. All builds use a checkout with no submodules. Linux also runs formatting, clippy, the browser application build and Rust 1.88 checks for the crates that still support it. The browser build compiles Catallax into the same `wasm32-unknown-unknown` module as the application. Linux and macOS also drive the rendered Catallax bracket and drawing flows, retaining screenshots and part files as artifacts. No job needs SMLib, Emscripten or a C++ kernel toolchain.

A Catallax revision-only change in `Cargo.lock` or a `Cargo.toml` selects all eight Linux units, including the adapter and recipe tests, app scenarios, rendered bracket and STEP validation. In `Cargo.lock` the Catallax source revision must move, and every added, removed or changed package table must come from the official Catallax repository. This allows Catallax crates that the bump adds or removes, and new edges from Catallax crates to packages already locked. Package source decides, not package name. Every other package table must stay the same, including workspace members, so a new third-party crate keeps the broad rules. A manifest may change only the `rev` of dependencies from the official Catallax repository; adding a dependency to an application manifest, even a Catallax one, keeps the broad rules. Other edits in the same diff still add their required checks. macOS checks revision-only kernel moves at release, accepting that a kernel difference visible only on one platform may reach main first.

Inside the application job, a revision-only Catallax move on a pull request runs only the scenarios that use a kernel part the move changed, plus the `bracket` scenario as a smoke test. `ci/kernel-parts.json` sorts every Catallax path into ignored (documentation, evidence, the site, tests and release tooling), shared core, or one or more named parts such as `fillet`, `draft`, `import` or `step`. Each entry in `ci/scenario-inventory/` lists the parts its scenario uses under `kernel_parts`. The select job fetches the trees of the two Catallax revisions, without file contents, and compares them. Every scenario runs when shared core changes, when a path matches no entry, when a Catallax manifest or lockfile changes beyond Catallax's own version numbers, when a scenario has no list, or when the fetch fails. A move that changes no part runs only the bracket. The base and candidate maps and lists both apply, so a pull request cannot narrow its own scenarios by editing them. Any other edit beside the move keeps every scenario. The eight Linux units, the workspace archive and the application job's proof cell do not change. Main pushes, the nightly run, release branches and manual qualifications run every scenario. The select job's log names the changed parts and how many scenarios run. `floor_parts` in `ci/test_checks.py` derives the parts a scenario's steps show, and lint fails when a list leaves one out; a list may name more.

Within Hosted CI, changes limited to `.github/workflows/`, `ci/` and `docs/ci.md` select lint and its Python CI tooling tests. Job definition edits also select the affected jobs in `hosted.yml`. Changes to a shared workflow `env` or `defaults` select that workflow's jobs; unreadable workflow structure or shared YAML nodes retain the broad rules. Package workflow edits select the affected package definitions. Selector, gate, registry, helper and documentation edits alone need only lint. Scenario JSON edits additionally run the application job and Linux workspace tests because Rust regressions also read those fixtures. Changes under `ci/fixtures/` also select their mapped consumers. Changes to the Chromium check definitions in `ci/browser-checks/` select the web job. The select job and gate still run. Source and lockfile changes keep the normal selection rules, including CI consumers, and explicit qualification dispatches and release branches retain their full checks. Both the accepted base selector and candidate selector apply, so a policy edit cannot remove checks still required by the base.

A Rust file whose base or candidate text holds a desktop `cfg`, `cfg!` or `cfg_attr` (target OS, family, vendor or environment, `windows` or `unix`) is platform source. So are the native window, GPU setup and dialog files `soliddraft-app/src/main.rs`, `app/workspace.rs` and `platform.rs`, and `soliddraft-cli/src/screenshot.rs`, whatever they contain. Under `soliddraft-app/src/viewport/` every file is platform source except five reviewed shared UI and math files: `camera.rs`, `dimensions.rs`, `environment.rs`, `mod.rs` and `pick.rs`. These run the Linux checks only, unless either side of the edit adds a desktop `cfg` or names `wgpu::`, `winit::`, `rfd::`, `raw_window_handle::`, `std::os::`, a `.wgsl` file, `NativeOptions`, `WgpuConfiguration`, `SurfaceConfig` or `run_native(`. The `egui_wgpu` paint callback alone does not count. The renderer, assembly renderer, look tiers, offscreen capture, every shader and any new viewport file keep the macOS checks. This is a file policy, not a dependency analysis: native setup moved behind a helper in a shared file must be rejected in review. Shared code can still differ on another platform; release qualification runs every platform, Windows included.

A Linux job exports the bracket as STEP, STL and 3MF and opens the STEP in OpenCASCADE through `ci/check-step.py`, which needs `cadquery-ocp`; see [part export](exchange.md#the-opencascade-check). The application-scenario job also uses this OCP 7.9 check for saved-part exports. Its `iges-export` scenario uses OCP 8 with `ci/check-iges.py` to read the bracket directly without healing, preserving exact analytic surface kinds and checking its deviation certificate. Every `checked_step_export` additionally calls `tools/checks/raw_step.py`'s `valid()` from `.ci-catallax` at the exact adapter pin, using a separate `.ci-ocp8` virtual environment with `cadquery-ocp==8.0.1.1.0`. It checks the binding version and checkout revision, and fails on missing bindings or raw-invalid STEP. The standard and direct no-healing checks retain separate stdout and stderr reports. An `exports` item with `raw_valid: true` also invokes the direct STEP reader, without requesting mass properties.

Run `ci/bootstrap` once to install the repository pre-push hook. It sets `core.hooksPath` to `ci/hooks` in the repository config and needs no sudo or dotfile changes. The hook and hosted lint job both run `ci/run lint`: formatting, clippy with all workspace targets and features, and the Python CI tests. Rust with rustfmt and clippy, and Python 3.11 or newer, must be installed.

`ci/tools` pins cargo-nextest 0.9.148, sccache 0.19.0, the two existing trunk versions, cargo-packager 0.11.8 and syft 1.42.3. `ci/bootstrap --tools PREFIX [TOOL]` installs only under that prefix and defaults to cargo-nextest. Downloaded archives require their pinned SHA-256. The marker also records the installed executable's checksum, which is verified before reuse. This mode does not change hooks or dotfiles. Add `PREFIX/bin` to `PATH` to use the tool.

The pinned-tool action first reuses a verified installation under `RUNNER_TOOL_CACHE`, then restores an actions/cache entry keyed by tool, version, platform and archive checksum. Only a miss downloads, through the pinned public release-asset API with five attempts and exponential backoff for HTTP 429, 5xx and connection errors. Exhaustion names the missing tool and error. A successful installation is cached immediately, even if a later test fails. Cargo-packager publishes no binary assets, so its cached installation comes from a locked source build with three attempts. Tool versions do not change when a release download fails. Trunk receives cached wasm-bindgen 0.2.129 from Cargo.lock and each trunk version's original wasm-opt default, 131 for hosted checks and 123 for release packages, on PATH. The Linux package job also caches and verifies the three AppImage helpers and their runtime, then seeds cargo-packager's helper directory. The runtime is supplied through `LDAI_RUNTIME_FILE` to prevent appimagetool fetching it again. Their upstream continuous releases have no version numbers, so `ci/tools` pins exact asset IDs and SHA-256 values.

Linux and macOS compile their selected tests once at test optimization level 2. For understood pull request changes confined to Rust source/tests and ordinary documentation, the archive builds only the affected workspace packages and their transitive consumers, keeping optional, test, target and removed base-manifest dependency edges. An edit limited to existing top-level integration tests in one crate can build just those test binaries if neither tree references their names from other Rust files and the manifest uses automatic test targets. Nested helpers, new/deleted/renamed tests and explicit test targets keep package coverage. Manifest, lockfile, toolchain, build script, CI helper, policy, non-Rust fixture, asset and unknown edits retain full workspace coverage. Mixed scenario JSON and Rust edits also retain full workspace archives and all scenarios, so an unrelated Rust edit cannot remove fixture-consuming tests required by the scenario-only diff. When Hosted CI builds test archives for a push, nightly audit or manual qualification, it uses the full workspace. Linux groups the current test binaries by their summed recorded case durations, assigning longer groups to the lightest worker. It uses four workers below 4,800 recorded CPU seconds and eight above that threshold. Each worker receives a native nextest archive containing only its assigned binaries and the full live test listing. The consumer checks that every assigned case exists in its archive. This avoids downloading the complete workspace archive on every worker. Four required Linux shard checks retain their existing names, validate every partition against its live inventory digest, reject missing or duplicate cases, and publish grouped JUnit reports. Two macOS shards reuse their full OS archive and balance individual cases. `ci/balance.py` uses the current runnable tests and the platform's recorded median durations, then supplies exact test filters to nextest. Linux reads `ci/test-durations.json`; macOS reads `ci/test-durations-macos.json`. New or renamed tests get a one-second weight and still run once. Tests run in duration priority order within each shard. Ignored tests stay ignored. The two macOS shards limit contention for the owner's five macOS slots. Each build job runs `cargo test --doc` for its selected packages in a separate step because nextest does not run doctests. The runner uses Cargo metadata to check for library targets within those packages; if none exist, it reports documentation tests as not applicable. Cargo retains control of the selected libraries' doctest settings. An unselected library elsewhere in the workspace does not count. Integration-test binary selection still runs its crate's library doctests when present. Metadata errors, invalid package selections and failing doctests remain failures. Before archiving, nextest must discover at least one test in the complete selection. An empty shard of a small archive is allowed; a missing, malformed or empty work selection fails before any archive or scenario command runs. The execution jobs require a GPU adapter, set `LP_NUM_THREADS=1` and publish JUnit reports. Their nextest profile has a ten-minute per-test hang guard. It was added after a full healthy 997-test replay whose longest test took 206.668 seconds; it is not a PR speed budget. Linux installs Mesa Vulkan; macOS uses Metal.

Native input tests use `ribbon::click_at` for sketch endpoints and UI controls. `ribbon::pick_at` first waits for a current GPU ID-buffer sample and is only for solid viewport picks. Sketches do not issue those samples, so using it there stalls before the pointer press. The `sketch_diagnostics` triangle regression closes the missing edge with L and two pointer clicks, refreshes diagnostics, undoes and redoes the edge, then saves and reopens. It checks the exact open and closed sketch states and the session-local report reset. Build this target separately with `cargo test -p soliddraft-app --test suite --no-run`; its isolated reproduction keeps the 180-second runtime guard: `timeout 180 cargo test -p soliddraft-app --test suite sketch_diagnostics::feature_checks_refresh_after_native_edits_undo_redo_and_reset_after_reopen -- --exact --nocapture`.

Use `ci/run test-build ARCHIVE [SELECTION]`, `ci/run test-build-shards DIR [SELECTION]`, `ci/run test-doc [SELECTION]` and `ci/run test-shard ARCHIVE K/N [METADATA [INVENTORY]]` for the same commands locally. The optional metadata path records live inventory and selected-case digests for the required result checks. A full inventory path selects binary grouping for filtered Linux archives. The shard build command writes its matrix outputs to `GITHUB_OUTPUT`. Without a selection file, build and documentation commands cover the full workspace. The build and application jobs download the select job's `check-selection` artifact rather than calculating another diff. Its `work` object and the selection summary record packages, test targets and scenarios; `null` means full coverage. Base and candidate work plans are united, with full coverage winning. A base selector that predates work plans requires full work, so the transition runs the full selected jobs once. `1/1` runs the full archive. Archives extract into the checkout's `target` folder so CLI tests can find their compiled `CARGO_BIN_EXE` paths. Build and run at the same checkout path. Linux archive producers use `/home/runner/work/soliddraft/soliddraft`, matching the hosted consumers. A boat producer clones the same checkout there before compiling; its local action files stay in the original workspace. This preserves the absolute fixture and executable paths Rust embeds through Cargo. Consumers check their path before running. Compiler cache keys retain absolute paths for the same reason. `--workspace-remap` also keeps source and fixture working directories correct. The web check remains `cargo build -p soliddraft-web --target wasm32-unknown-unknown --locked`.

Only main saves whole-target Rust caches. GitHub-hosted jobs and the small MSRV check on boat download them. Compatible jobs share keys; the cache action also separates compiler versions, host platforms and Cargo environment settings. The adapter, STEP and application jobs, and the GitHub-hosted Linux archive, also use sccache 0.19.0 with GitHub's cache backend, which saves individual compiler outputs on ephemeral boat and GitHub runners. The boat archive skips this cache: its exact-commit repeat went from 8:50 to 8:56 despite rising from 103 to 404 hits. The GitHub archive improved from 19:22 to 14:38. These measurements are attempts 1 and 2 of the [boat qualification](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/42641612152) and [GitHub qualification](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/42641619814). Its namespace includes Cargo.lock and the Catallax manifest pin. Tool binaries have their own versioned cache keys. sccache also hashes compiler identity and compiler options. Only runs of `main` write to it; pull request and branch runs read `main`'s entries and write none (see [Downloads](#downloads) for the shared 10 GB). The cache is optional: installation or server-start failure leaves the compiler unwrapped, and server startup has a 30-second budget. Server communication errors can fall back to local compilation. Each cached compilation job prints sccache hit and miss counts; statistics failures do not fail a build. Its server uses a job-specific socket and stops after statistics are collected, so a later job cannot inherit a previous job's runtime token. The server stays alive through long linker calls to retain the complete hit counts.

Linux and macOS archive producers use the shared compiler cache where measured useful. The cache starts within a 30-second budget and compilation continues without it when unavailable. The macOS archive producer also tries long-range zstd compression before upload. `ci/compact-archive.py` compares SHA-256 hashes of the complete decompressed payloads before replacing a smaller archive. It skips archives below 64 MiB and keeps the original if zstd is missing, compaction fails, the result is larger or the 120-second budget expires. This does not change test binaries, fixtures or case selection.

`select` and the merge gate run on GitHub. Selection reads `RUNNER_BOAT_OK_AT` and `RUNNER_BOHN03_OK_AT`, maintained by a separate health publisher every five minutes. Missing, malformed, future or at least 15-minute-old timestamps mean unavailable. Boat also requires `USE_BOAT=true` or an explicit manual `benchmark_boat` dispatch. Only runs started and triggered by BohnBawerick, with pull requests authored by that account from this repository, can use private runners. Each consuming job repeats that trust guard independently of the selection script. The small minimum-Rust Cargo check prefers boat-large, then an online bohn-03, then GitHub. Bohn-03 uses one build worker and leaves this small check cold. A target under its runner tool cache still rebuilt all 291 units in successive checks of 18:01 and 17:50, so that ineffective cache setup was removed. A measured cold adapter run spent 32 minutes compiling and was still testing at 46 minutes, so adapter and full-workspace lint jobs bypass the laptop. Heavy Cargo jobs, Ubuntu archive production, STEP and application jobs prefer boat-large and fall back to GitHub because native NixOS archives are not portable to Ubuntu and bohn-03 has no sudo or Vulkan setup. Archive-consuming shards stay on GitHub to avoid the known boat stalls on the 4 GB test archive. Health is a preflight snapshot; a runner disappearing afterwards still requires a rerun.

Application checks run as a fail-fast-disabled matrix. The proof cell retains release geometry, raw STEP, live-display and pinned-question replay checks. Three scenario cells partition the current selected scenario inventory by `ci/scenario-durations.json`. Every cell builds locally with the compiler cache, so boat downloads no release-binary archive. The merge gate requires the entire matrix. Evidence artifacts are `application-loop-proof` and `application-loop-1` through `application-loop-3`.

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
Each measurement asks for mass properties from the Inspect strip and ends when the
Details panel draws the kernel worker's volume, read through the module's read-only
`shown_details` export. No task on the page's thread may run 250 ms or more meanwhile.
The plate must draw 108000 mm³. The check then makes the worker fail by starting it again
on a module that is not the application, checks that the page keeps running, and requires
a new worker to measure the plate and flange. It asks for the whole part and replaces it
with a new part before the answer arrives. Two new parts then each get a 60 x 40 x 20 mm
block, whose kernels give them the same body id: the first block draws 48000 mm³ once
measured, and neither block shows a volume before its own measurement. Its clicks go to
fixed points of a 1400 x 813 page, which the web job sets before opening it; a narrower
page folds the menu bar into one Menu button, so the check refuses any other size.
Software rendering can make one frame take longer than any fixed pause, so the check
waits on what the page drew. `shown_details` is empty once a frame draws no Details
panel: the check clicks a feature tree row only after the options panel, which covers
the rows, has closed, and confirms the row by the feature name Details draws. A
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

`edit-speed.yml` watches how long a person waits for five ordinary edits. It builds two commits, alternates them on one CPU with one warmup pair and nine measured pairs, and writes the medians to the run summary and the `edit-speed` artifact. It fails when an edit's median click takes a tenth longer and 20 ms more, and lost at least eight of the nine pairs. In 18 earlier runs none rose by more than 3.3 percent. Two release builds take most of an hour, so no merge waits for it. Every night it measures main against the last main that passed, and the nightly report opens the issue "An edit is slower on main" with the edit's name and the merges in between. By hand it measures a branch against the point where it left main:

```sh
gh workflow run edit-speed.yml --ref <branch>
```

Do that for a change on the rebuild path or a new Catallax pin when speed is the question. A slower edit that is meant is accepted by a run on main with main's own commit as `base`. It no longer compares the answers of the two builds: in 589 runs that found 14 differences, and whether an answer is right is for the tests to say.

The same job writes the CPU model from `lscpu` and a calibration figure above the medians, and keeps both in `host.json`, `lscpu.txt` and `report.json` in the artifact. The figure is the fastest of seven rounds of a fixed pure-Python workload on the pinned CPU, so it uses no SolidDraft or Catallax code. A different Python version moves it, so it is printed with the Python version. Read the results by these rules:

- Take a percent reduction only from pairs in one job.
- A one second verdict names the CPU it was measured on.
- Do not compare runs on different CPUs in milliseconds.

`roadmap.yml` checks that `ROADMAP.md` is a byte-identical copy of Catallax's `ROADMAP.md` on Catallax's default branch. It runs on pull requests and pushes to `main` that touch `ROADMAP.md` or the workflow, once a day and on manual dispatch, so other pull requests never wait on it. A difference fails the job, names the source URL and prints the diff. Change the roadmap in Catallax first, then copy it here.

`packages.yml` provides the shared installer and portable-archive dry run. Hosted CI calls it for packaging and check-policy changes, and includes its result in the merge gate. Its `windows` input, off by default and always on in `release.yml`, adds the Windows package, the C runtime check and the Windows files in the release inventory. `packaging/release.py desktop` lists the desktop package cells. `release.yml` calls the same jobs after validating the source. Manual dispatch is a non-publishing dry run. Version tags publish only after a successful Hosted CI push run on the matching release branch at that exact commit; Pages remains disabled behind a repository variable. See [releasing](RELEASING.md) for artifacts, signing secrets, smoke checks and the first-release gate.

`ci/check-registry.json` maps selection units to one or more workflow jobs. Each workspace test unit requires its OS build job and its aggregate shard result. Failed, skipped, cancelled or missing required jobs fail that selected unit. The always-running `Merge gate` requires success from every selected unit, rejects unexpected jobs and failed selection, and compares the base registry with the candidate. A removed unit needs an explicit retirement record with a reason. The gate reads only its own run's dependency results. Selection reasons and the gate verdict appear in the job summaries. Repository merge policy must require this check; this change does not alter repository settings.

`ci/scenario-inventory/<id>.json` registers each application scenario and its owners. Native UI records live in `ci/scenario-inventory/native-ui/`. The `bracket` acceptance scenario runs MCP document commands through the real adapter at Catallax `e4e6df4b2c400481068f35fd08ce7a739a2c3b4a`. Its 32 steps check measured geometry, suffix rebuilds, width editing, undo/redo, save/reopen, drawing generation and checked STEP export. A refused zero-depth edit preserves revision and features. The result records the app checkout revision and kernel pin. The 25 existing steps and their accepted click-budget gaps stay unchanged. A pull request limited to scenario JSON and ordinary documentation runs only the changed scenario files in `application-loop`; Rust source, helpers, fixtures, policy edits and uncertain changes retain every scenario. A revision-only Catallax move selects scenarios by kernel part, as described above. A deleted scenario retains full coverage of the remaining inventory. The application job still runs its release-geometry, live-display and pinned-verifier checks. Its scenario runner verifies that selected paths exist, rejects empty plans and continues through every selected scenario after a failure before returning a failing status. Base and candidate plans both apply, and nightly, push and manual runs retain all scenarios. The `lattice` and `gyroid` scenarios check each certified STL with an independent oracle named by the step: `ci/check-lattice-stl.py` by default, `ci/check-gyroid-stl.py` for `"kind": "gyroid"`, and `ci/check-graded-stl.py` for `"graded-lattice"` and `"graded-gyroid"`. An unknown kind fails the export. The `graded-fields` scenario also exports each designed state's mass stand-in with `"stand_in": true`; `ci/check-field-moments.py` checks its moments, and those of the `field_mass` tool on a step with `"moments"`, against the V7d design's independent references, and checks the STEP file's envelope and solids, with OpenCASCADE where its binding is installed. A stand-in export with `"replay"` asks the pinned `catallax-verify` the same `catallax-stand-in/1` question for the step's native recipe and requires the same bytes. A scenario's `max_action_work` caps every step's whole work, click and background calls together. Every fresh CLI export runs its whole request, opening and rebuilding the part included, on one allowance, 100,000,000 units by default, and its check records whether the request used more than the 20,000,000-unit target. An export's `max_work` lowers it (`soliddraft export --max-work`), and the runner caps both that request's work and the work a field or stand-in report states; a B-rep report states none, so its request's work is the evidence. A refused export with a `sentinel` must leave that existing destination's bytes unchanged. A step's `checked_step_max_work` does the same for a `checked_step_export`, and its `step_oracle` adds `ci/check-step-oracle.py`, which reads the STEP file directly and ordinarily and checks one valid solid, surface kinds, converged volume, strict material points and, where a step names them, shared rings and holed planes against a design's independent values. Broader packaged edit/reopen checks remain follow-up work.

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

Run CI tooling checks with `python3 -m unittest discover -s ci -p 'test_*.py'`. The lint job always runs this suite, including the frozen designer routing and gate fixtures.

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

`ci/install-rust-toolchain.py` reuses an installed `stable` only when it is at least the highest
`rust-version` the workspace declares, and updates it otherwise. A test compares that number with
every package in `Cargo.lock`, so a dependency that needs a newer Rust fails it until the workspace
crate using it declares the same. A numbered channel, such as the minimum-version job's `1.88`, is
used as asked.

## Hosted manufacturing information checks

The `step-opencascade` job compares OpenCASCADE's PMI readback with the fixture expectations. It checks the original P1 bracket, the new-kinds plate and the countersunk-hole plate on export and re-export. It also checks the P1 saved views and the received and patched STEP files. For saved views it checks projection, orientation and window, plus the name and resolved face of each displayed callout. OpenCASCADE reads the P1 bore finish through its graphical callout. The expectations list fields the reader cannot transfer. See [the OpenCASCADE checker](../ci/check-step-pmi.py).

The same job compares the received and patched P1 files record by record. It checks the changed flatness value, the retained records and a byte-identical no-edit copy. It also reads the P1 3D PDF and its U3D stream to check the mesh, saved views, callout visibility, leader endpoints and Acrobat compatibility fields. Interactive rotation and view switching require a reader. See [the STEP patch checker](../ci/check-step-patch.py) and [the 3D PDF checker](../ci/check-pdf3d.py).

The job also writes the P1 bracket's inspection requirements through `export_qif`. xmllint validates the file against the QIF 3.0 schema, kept unchanged in `crates/soliddraft-exchange/tests/qif-3.0`. The same script reads each requirement back against the inspection CSV: its faces, values, limits and datum order. See [the QIF checker](../crates/soliddraft-exchange/tests/check-qif.py).

The `step-nist` job checks the exported STEP files with the NIST STEP File Analyzer. The gate fails on any finding SFA reports (its reader's errors and warnings, and the messages on its error channel) and compares entity data and item names with the fixture expectations. It gives SFA the options file as the fixed relative name `options.dat` and fails unless SFA says it read it, because `sfa-cl.exe` silently drops an options path that holds letters of one of its command words, such as "vi". Those results cover the syntax and readback checks, with no claim of strict AP242 rule conformance. The job keeps a reading for each file in the `sfa-readings` artifact. See [the NIST checker](../ci/check-step-sfa.py).

## Windows runs on release branches

Windows runs on GitHub-hosted runners, which cost paid minutes, so only release work selects it. A push to a `release/` branch selects `test-windows` and `package-windows` with every other unit, and `release.yml` always builds the Windows packages, so dry runs and tags publish them. Pull requests, main pushes and the nightly run skip Windows. A Windows-only fault can therefore land on `main` unnoticed until the next release branch or catch-up run.

The [NIST readback check](#hosted-manufacturing-information-checks) belongs to the `step-opencascade` unit and runs on `windows-latest` without building anything, whenever that unit is selected, pull requests included. Its installer takes SFA from the pinned NIST commit through [the download cache](#downloads) and installs the IFCsvr toolkit without a window. Windows Server enables data execution prevention (DEP) for every program. DEP rejects the exception handlers in the reader's in-memory COM extension, causing `sfa-cl.exe` to exit at "Connecting to IFCsvr" with 0xE06D7363. The install step uses `Set-ProcessMitigation` to turn DEP off for `sfa-cl.exe` only. The hosted runner has no Excel, so the check uses the entity CSVs and the syntax checker. `sfa-cl.exe` closes every running Excel instance before reading a file, so the check refuses to run while Excel is open. Never run it on a desktop in use.

The routing rules name Windows, and the frozen routing fixtures pin them. `select()` in `ci/select-checks.py` drops the two units last unless `windows_selected()` allows them, and the accepted selector goes through the same function without that permission. The candidate selection is united with the accepted one, so the accepted selector never removes Windows. The merge gate skips Windows when it is unselected. When Windows is selected, the gate requires it to be green like any other unit.

To test Windows outside a release branch, dispatch Hosted CI manually with `windows_catch_up` on. The selector ignores that input on every other event. The run is a full qualification plus both Windows units.

`test-windows` runs as four shards. Each shard builds the workspace tests and runs its nextest partition, and the first shard also runs the documentation tests. A single `cargo test --workspace` job ran past GitHub's six-hour job limit at 0.11.1, so the work is split. Each shard builds for itself rather than sharing a test archive as Linux and macOS do, because the archive scripts have not run on Windows. Windows renders on Direct3D 12's software adapter, which takes some rendered app tests past ten minutes, so its per-test hang guard is 30 minutes; Linux and macOS keep ten.

## CI file consumers

Add a TOML fragment under `ci/ownership/` when adding a Rust ownership area. Keep related paths in the same area, and run `python3 ci/check-ownership.py` to check imports and path ownership.

For a Chromium check that uses the standard demo setup, add a JSON entry under `ci/browser-checks/` and map its script in the matching consumer fragment. The web job runs these entries in filename order. Checks with their own fixture generation, browser setup or artifact uploads still use explicit workflow steps.

The import-fields and feature-regression checks wait for the Command Palette's browser text focus and the intended first result before pressing Enter. They verify the dispatched command through `soliddraft-feedback`, then wait for the expected document, pane, or other app state before continuing. A timeout reports the last observed state instead of repeating the input.

`ci/check-consumers/` holds one JSON fragment per feature or CI area. The selector combines their `files` and `patterns` maps without allowing duplicate keys. `files` maps exact paths to unit names, or to `"all"` for every unit and package. `patterns` maps full-match regular expressions to unit names. Lint always runs, so an empty list means no other job reads the file.

The selector looks up every changed `ci/` path, for all statuses and for both sides of a rename or copy. A deleted or renamed-away path may use the base map. The result is united with every other path's selection, main pushes with non-CI changes retain all eight Linux units, release branches retain every unit and package, and normal manual dispatch retains all of them except the Windows ones. The explicit baseline refresh dispatch is separate and selects only its generators.

Every tracked file under `ci/` needs exactly one entry, even when the diff does not touch it or another path already selects everything. An unmapped file, an invalid map or a path with two matching entries makes `ci/select-checks.py` exit nonzero without writing a selection, on every event, so the `select` job and the merge gate fail. A new script needs an exact entry in its feature fragment; add a fragment for a new feature. A mixed change also applies the normal consumer rules. A new one-level scenario file matches the pattern and needs no map edit.

The running selector and its map are the candidate policy; `--head` names the tree they judge. The accepted selector runs from the base commit with the base map, so a candidate map edit cannot remove a consumer. If the accepted selector cannot judge a path, or its map is unreadable, every unit and package except the Windows ones is selected and the `base:` reason says why. A commit whose selector predates the map has no base map to read, and its older rules apply.

| Path | Jobs beyond lint | Reader |
|---|---|---|
| `ci/browser-journal.js` | `web` | Browser journal check in the web job |
| `ci/browser-kernel-worker.js` | `web` | Browser kernel worker check in the web job |
| `ci/check-web-size.py` | `web` | Builds the browser application in the web job and reports each WebAssembly module's size and the build's peak memory in the job summary. It fails before the build starts when the module cargo linked is over 198 MB, and after it when the written modules are over 185 MB, both while the runner still has room to process them |
| `ci/test_web_size.py` | none | The size limit, in lint |
| `ci/browser-edit-off-thread.js`, `ci/check-edit-off-thread-trace.py` | `web` | Detect main-thread bracket builds with a runner-scaled budget. For both edits, Undo and Redo, the trace check bounds the page thread's CPU time, and its own time with 15% headroom. Own time is elapsed time less the time the thread was preempted, which the check records from the kernel's context switches. |
| `ci/browser-part-check.js` | `web` | Browser Inspect > Precision in the web job |
| `ci/browser-ai.mjs` | `web` | Browser check: a visitor connects their own AI, asks it, changes to another, and each key goes only to its own service |
| `ci/browser-preferences.mjs` | `web` | Browser preferences check in the web job |
| `ci/browser-manufacturing-information.mjs`, `ci/fixtures/pmi/p1-bracket-pmi.step` | `web` | Browser check: Import STEP reads the bracket's manufacturing information, and the items stay on their faces through save and a fresh reopen |
| `ci/browser-field-preview.mjs`, `ci/fixtures/field-preview/*` | `web` | Browser check: lattices and gyroids show labelled field previews, exports run only the certified routes, a refused export writes nothing, and a refused field is marked with its reason |
| `ci/check-consumers/` | all | The selector; it controls its own obligations |
| `ci/check-gate.py` | all | Merge gate, and the gate tests in lint; it controls mandatory checks |
| `ci/check-registry.json` | all | Merge gate, and the wiring tests in lint; it controls mandatory checks |
| `ci/select-checks.py` | all | Selection job, and the routing tests in lint; it controls its own obligations |
| `ci/check-field-moments.py`, `ci/check-graded-stl.py`, `ci/check-gyroid-stl.py`, `ci/check-lattice-stl.py` | `application-loop` | Called by `ci/run-scenarios.py` |
| `ci/check-step.py` | `step-opencascade`, `application-loop` | OpenCASCADE job, and called by `ci/run-scenarios.py` |
| [PMI checkers](../ci/check-consumers/step-pmi.json) and [PMI fixtures](../ci/check-consumers/fixtures-pmi.json) | See the linked maps | [Hosted manufacturing information checks](#hosted-manufacturing-information-checks), browser STEP import and Python discovery in lint |
| `ci/edit_speed.py`, `ci/test_edit_speed.py` | None | The nightly `edit-speed.yml` workflow, and Python discovery in lint |
| `ci/balance.py`, `ci/test-durations.json`, `ci/test-durations-macos.json` | `test-linux`, `test-macos` | Current test inventory partitioning |
| `ci/scenario-durations.json` | `application-loop` | Current scenario inventory partitioning |
| `ci/install-tool.py`, `ci/tools`, `ci/bootstrap` | all | Pinned tool installation and cache identity |
| `ci/select-runner.py` | all | Private runner trust and availability selection |
| `ci/test_ci_speed.py` | None | Python discovery in lint |
| `ci/run-selected.py` | `test-linux`, `test-macos`, `application-loop` | Validates the selected work and invokes archive, documentation and scenario commands |
| `ci/fake_mcp_server.py` | `application-loop` | Used by `ci/test_scenarios.py` in both jobs |
| `ci/known-over-budget.json` | `application-loop` | `ci/run-scenarios.py`, the lint inventory tests, and `packaging/release.py`; see below |
| `ci/run-scenarios.py` | `application-loop` | Scenario steps, and `ci/test_scenarios.py` in both jobs |
| `ci/scenarios/[^/]+\.json` | `application-loop`, `test-linux` | Scenario steps, Rust regression fixtures and lint inventory tests |
| `ci/test_scenarios.py` | `application-loop` | Python discovery in lint, and the application job |
| `ci/run`, `ci/nextest.toml` | `test-linux`, `test-macos` | Shared lint/test commands, pinned nextest and its test profile |
| `ci/hooks/pre-push` | None | Local pre-push lint hook |
| `ci/check-ownership.py`, `ci/ownership/` | None | `ci/test_ownership.py` |
| `ci/gate-cases.json` | None | Gate tests in `ci/test_checks.py` |
| `ci/routing-cases.json`, `ci/routing-replays/*` | None | Routing tests in `ci/test_checks.py`; frozen test input, not live policy. Each file has its own exact entry |
| `ci/kernel-parts.json`, `ci/scenario-inventory/` | None | The selector's scenario plan for a Catallax move, and the inventory tests in `ci/test_checks.py`; the base and candidate copies both apply |
| `ci/test_checks.py`, `ci/test_ownership.py`, `ci/test_run.py`, `ci/test_selected_work.py`, `ci/test_scenario_bundles.py`, `ci/test_workflows.py` | None | Python discovery in lint |
| `ci/cargo-cache.sh`, `ci/check-unchanged-tests.py`, `ci/compare-scenario-bundles.py`, `ci/public-items.py`, `ci/refactor_baseline.py` | None | Manual commands; no workflow runs them |
| `ci/scenarios/p3-rounded-boss.md` | None | Description only; scenario runs read JSON |
| `ci/scenarios/p5-flanged-housing.md` | None | Description only; scenario runs read JSON |

`ci/known-over-budget.json` has one more reader. `packaging/release.py` reads it for the release notes, called by the Linux `assemble` job in `packages.yml`, which also runs when Hosted CI calls the packaging jobs. An edit to this file does not rebuild packages because `Inventory.test_known_gaps_render_release_notes` runs that reader in lint. This is the only such substitution. Any other file that packaging reads must list the package units.

The versioned `release_limitations` records disclose measured strict timing failures and export timeouts in release notes. They do not add scenario exemptions or change budgets, work caps or recorded timing baselines. The scenario runner reads the existing `steps` entries separately.

## Superseded runs

A new push to a work branch cancels the older Branch check run for that branch. Each work branch has its own concurrency group.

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
