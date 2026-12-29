# SolidDraft in the browser

The browser runs the same egui interface and wgpu viewport as the desktop app. The page's WebAssembly module includes Catallax for geometry operations on the interface thread. Catallax's current operation limits apply on both platforms.

The page has one thread, so long kernel work moves to a Web Worker with its own memory and Catallax kernel. The first job starts the worker, which instantiates the page's own compiled WebAssembly module, so nothing more is downloaded or compiled. Jobs wait until the worker has initialized. A job sends the part's saved bytes. The worker rebuilds them, reuses builds from the previous job, and answers with plain data. Mass properties and scripts run there. The interface accepts an answer only for the document revision that asked, and a newer job of the same kind replaces one that has yet to start. A job that fails the worker says it stopped unexpectedly, and a worker that cannot load the page's module, as after an update, says to reload the page. The reason goes to the browser's console. The part on screen stays as it was and the next job starts a new worker.

A small Rust server serves the web build. A visitor connects their own AI in Preferences, AI; the key stays in their browser and each request goes straight to the service (see [the assistant](assistant.md#in-the-browser)). A server with a key of its own also lends its AI to visitors, through a relay that keeps that key on the server. Tools execute in the browser against the part there. Files open by upload and save by download; the server stores no parts.

The viewport draws through WebGPU where the browser offers a hardware adapter. A software WebGPU adapter, such as SwiftShader on a machine without a usable GPU, refuses buffers the viewport maps at creation, so the page draws through WebGL there.

Preferences are kept in the browser, in the site's localStorage under `soliddraft-settings`, as the same JSON the desktop app writes to `settings.json`. That storage belongs to one browser profile: the server has no route that receives settings, so two visitors, two browsers or a private window never see each other's choices. When the browser blocks or fills site storage, a change still applies until the page is reloaded or closed, and Preferences says so.

Documents stay in the browser too, in the site's IndexedDB database `soliddraft-documents`. The page opens on the start page, whose recent list holds the last eight parts, assemblies and drawings this browser opened or saved, with their file bytes, because a page cannot open a file again by its path. Autosave keeps recovery copies of unsaved work there, under a session id the tab holds a Web Lock on. A copy whose tab was closed or crashed is offered at the next visit, in the same Recover documents window as the desktop's. Like the settings, this storage belongs to one browser profile and the server never receives it: two people on the site never see each other's files. `ci/browser-documents.mjs` checks this in Chromium, killing the browser in the middle of an edit.

Assemblies open in the browser too. The page has one thread, so an assembly loads on it a step at a time: each frame takes in display meshes for 4 ms, one part per step, and then the freshness checks, so the window keeps drawing while a large assembly arrives. The steps make the same document, meshes and freshness as the desktop's loader threads (`OpenOptions::same_thread`, which the browser always uses). The page has no folder either, so the parts an assembly places reach it as files handed over: Insert component uploads one or more part or assembly files, part files dropped on an open assembly are inserted, and File > Open takes an assembly together with its part files in one upload. When that upload holds more than one assembly, such as a parent and the subassembly it places, the page asks which one to open and holds the others with the parts. The page holds each such file for the session as an open document, its bytes in the session's revision store, and an assembly finds its parts there: to draw a part without a copy, to check whether it is current, for Update and for the exact solid a mate or measurement needs, which the page's kernel builds. An assembly opened without its parts shows them from the copies its file keeps, and says each file cannot be found. Make assembly places the open part from its own bytes, once it has no unsaved edits. Saving an assembly downloads one zip of it and every file it places that the page holds, each time, since the page cannot know what is beside a download; one that places no held file downloads alone. File > Open takes the zip back, and the recent list keeps the assembly. Configurations and the exploded view work as on the desktop, the Configurations panel opening in the options sheet. Pack and Go packs the assembly and the files the page holds for it into one zip, which downloads; Export USD downloads the `.usda` file (one zip when the materials have textures), and Export URDF, Export MJCF and Export SDF one zip of the file and its meshes. Form subassembly writes new files beside the assembly's, so it stays in the desktop app. `ci/browser-assemblies.mjs` checks configurations, the exploded view, Pack and Go and both exports in Chromium.

A STEP file that holds an assembly opens as one: the page reads its structure, the kernel worker builds one part file at a time while the page shows progress and Cancel, and the assembly shows unsaved, its parts held by the page ([exchange.md](exchange.md#step-assemblies)). It is saved and opened again as any other. The browser asks before a page with an unsaved assembly closes or loads again.

Feedback is saved privately in our Cloudflare inbox and GitHub issue tracker; optional diagnostics never include file contents or paths.

## Pieces

| Crate or file | What it does |
|---|---|
| `soliddraft-kernel-catallax` | The Catallax application entry, compiled into the desktop and browser app. |
| `soliddraft-web` | The WebAssembly entry point and `index.html`, built with trunk. `?demo` opens the sample part instead of the start page. |
| `soliddraft-app/src/web.rs` | The client of the site's own AI, upload and download. |
| `soliddraft-app/src/documents_browser.rs` | Recovery copies and the recent list in the browser's IndexedDB. |
| `soliddraft-app/src/kernel_worker.rs` | The kernel worker: its jobs, the page's client and the worker's half. |
| `soliddraft-assistant/src/relay.rs` | Provider-neutral stream events, followed by the response or error. |
| `soliddraft-server` | Static files and the assistant relay. |
| `deploy/web/` | Docker image, compose configuration and release deployment timer. |

## The server

`soliddraft-server --listen 0.0.0.0:8766 --web DIR` serves:

| Path | What |
|---|---|
| `GET /` and the files under it | The web build. Content-hashed files are cached for a year. The Docker build precompresses the WebAssembly module with Brotli and gzip. The server selects a supported variant and offers gzip for other responses of at least 16 KiB. |
| `GET /api/info` | Whether the assistant is on, with its provider and model or the reason it is off. |
| `GET /version` | The running build's commit and crate version. The commit comes from `SOLIDDRAFT_COMMIT`, or is `null` when unset. |
| `POST /api/assistant` | Runs one chat request and streams the reply as JSON lines. |

The site lends its visitors an AI when `ANTHROPIC_API_KEY` or `OPENROUTER_API_KEY` is set. Any other service is lent only when `SOLIDDRAFT_PROVIDER` names it, so a key that is on the server for something else does not put an AI on the site. `SOLIDDRAFT_MODEL` picks the model. Set `SOLIDDRAFT_NO_KEYCHAIN=1` on a server. Without a key, visitors connect their own AI. The reply goes out as it is written, so a proxy in front must not buffer it. When a visitor leaves, their request to the model stops within seconds. A visitor is told what went wrong in the app's own words, never in the service's, which can hold the site's key.

Anyone who can reach the server can use the site's AI and spend the configured key. Bind to localhost for local use. Put authentication and TLS in front of a remotely accessible server before configuring a provider key. The app sends its requests to the site with the visitor's login.

## Building and running locally

You need rustup, which fetches the Rust version in `rust-toolchain.toml`, trunk, the Rust WebAssembly target, and clang with llvm-ar. The kernel is Rust; clang compiles the script engine, which is C, to WebAssembly. No Emscripten and no WebAssembly SDK is needed.

```sh
rustup target add wasm32-unknown-unknown
(cd crates/soliddraft-web && trunk build --release --locked --dist ../../target/web-dist)
cargo run --release -p soliddraft-server -- --web target/web-dist
```

Open <http://127.0.0.1:8766/>. The kernel runs locally in the browser, including when the assistant is off.

Hosted CI builds the browser module. The Docker image builds the Rust server and uses trunk for the browser application. See [continuous integration](ci.md) for the native and browser checks.

The [release workflow](RELEASING.md) also produces a static browser zip and a GitHub Pages payload. Pages deployment remains off until the owner approves it. Static hosting runs the kernel locally without the relay; it does not need the Rust server or a public self-hosted service. A site with a content security policy has to let `/app/` connect to the AI services. `packaging/app-csp.mjs` makes that policy from the site's own: it names the page's scripts by their hash, so no other script runs in the app's page. `ci/deploy-pages.sh` uses it. The site's other pages have the same storage and still allow scripts written into them, and GitHub Pages sends no policy at all, so only an address of its own keeps a visitor's keys apart from the rest of a site.

## Release deployments

`deploy/web/deploy.sh --latest-release` serves the highest stable `vMAJOR.MINOR.PATCH`
tag by numeric version, including tags whose GitHub release is marked as a prerelease.
The tag must be reachable from `origin/main` or its matching versioned release branch,
for example `origin/release/0.1.0` for `v0.1.0`. The controller fetches both main and
release branches, including release-only commits. Before the first tag exists, it
deploys `main` once as a preview. Later main commits do not trigger deployments. Tags
are immutable; publish a new patch tag to fix a release.

The controller keeps its own clone, separate from development checkouts. Install the
controller and compose file outside that clone so a release need not contain either
file. The default install layout is:

```sh
install -Dm755 deploy/web/deploy.sh ~/.local/share/soliddraft-web/deploy.sh
install -Dm644 deploy/web/compose.yaml ~/.local/share/soliddraft-web/compose.yaml
~/.local/share/soliddraft-web/deploy.sh --latest-release
```

The first invocation clones the repository into `~/.local/share/soliddraft-web/src`.
It builds `soliddraft-web:candidate`, runs it on a temporary localhost port, and checks
`/version`, `/api/info`, the page and its application WebAssembly module before touching
the live service. The revision label and `SOLIDDRAFT_COMMIT` identify the source commit.
The image sets `SOLIDDRAFT_NO_KEYCHAIN=1`.

A failed build or candidate check leaves the live container alone. A failed live check
restores the old image. A successful deploy retains `soliddraft-web:previous` for manual
rollback. Failed commits are recorded in `~/.local/state/soliddraft-web/failed`; timer
ticks skip them until a newer release appears. Deploying an explicit ref retries it.
The lock in that state directory serializes manual and timer deployments.

The optional assistant environment file is `~/.config/soliddraft-web/env`. Keep it
outside the repository, readable only by its owner. Set `OPENROUTER_API_KEY` or
`ANTHROPIC_API_KEY` there, with optional `SOLIDDRAFT_PROVIDER` and `SOLIDDRAFT_MODEL`.
An absent or empty file lends no AI; visitors can still connect their own.

### Timer setup

Install the units for the user who owns the clone and can use Docker:

```sh
install -Dm644 deploy/web/systemd/soliddraft-web-deploy.service \
  ~/.config/systemd/user/soliddraft-web-deploy.service
install -Dm644 deploy/web/systemd/soliddraft-web-deploy.timer \
  ~/.config/systemd/user/soliddraft-web-deploy.timer
systemctl --user daemon-reload
systemctl --user enable --now soliddraft-web-deploy.timer
```

Enable lingering for that user if the timer must run without a login. The container's
`unless-stopped` restart policy handles Docker daemon restarts independently.
The timer checks every two minutes and does not require a GitHub API token.

The optional `~/.config/soliddraft-web/deploy.env` contains timer configuration, one
`VAR=value` per line. Export the same variables for manual deploys:

| Variable | Default or contract |
|---|---|
| `SOLIDDRAFT_WEB_SRC` | `~/.local/share/soliddraft-web/src` |
| `SOLIDDRAFT_WEB_STATE` | `$XDG_STATE_HOME/soliddraft-web`, falling back to `~/.local/state/soliddraft-web` |
| `SOLIDDRAFT_REPO` | The public SolidDraft Git repository |
| `SOLIDDRAFT_WEB_PORT` | `127.0.0.1:8766`, accepts a bind address and port |
| `SOLIDDRAFT_WEB_ENV` | `~/.config/soliddraft-web/env`, container environment only |
| `SOLIDDRAFT_WEB_COMPOSE` | `compose.yaml` beside the installed controller |
| `CARGO_BUILD_JOBS` | Docker build concurrency, defaults to 4 |
| `SOLIDDRAFT_WEB_BUILDER` | Optional executable replacing `docker compose build` |

A custom builder receives `SOLIDDRAFT_WEB_SRC` and `SOLIDDRAFT_COMMIT`. It must build
the image `soliddraft-web:candidate`, with the revision label and runtime environment
described above, listening on port 8766 with the web application included. This allows
host toolchains and shared compiler caches without baking host paths into the Dockerfile.
The runtime image must match the builder's ABI and include TLS certificate roots.
The builder owns its temporary files and cache cleanup.

Update the installed controller, compose file and units explicitly after changes to
`deploy/web/`. Deploying an application tag does not replace these operational files.

### Manual deploy and rollback

```sh
~/.local/share/soliddraft-web/deploy.sh v0.1.0  # explicit ref, including a failed retry
systemctl --user list-timers soliddraft-web-deploy.timer
journalctl --user -u soliddraft-web-deploy.service
curl -fsS http://127.0.0.1:8766/version
```

To roll back, stop the timer first and retain the same port and environment overrides
used for deployment:

```sh
systemctl --user stop soliddraft-web-deploy.timer
docker tag soliddraft-web:previous soliddraft-web:latest
docker compose -p soliddraft-web -f ~/.local/share/soliddraft-web/compose.yaml \
  up -d --no-build --force-recreate
```

The image carries the commit, so `/version` still identifies a rolled-back build.
Resuming the timer restores the newest release unless that commit has a failed record.
