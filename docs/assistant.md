# The assistant

The assistant connects SolidDraft to a model, and SolidDraft serves the same commands to outside agents over MCP. The assistant changes the part only through the command layer the ribbon uses, so everything it does is an ordinary feature in the tree that the user can undo.

## Crates

`soliddraft-assistant` holds everything that does not know about documents:

- `service`: the services a person can connect: names, addresses, key pages, model lists and good first choices (see [Services](#services)).
- `provider`: the app-owned `Provider` trait. `HttpProvider` talks to any service in the format its model takes. `MockProvider` plays back scripted or recorded streams through the same reader.
- `formats`: the four request and stream formats, each written from and read into the one shape a conversation is kept in.
- `http` and `stop`: the requests, from a thread on the desktop and with `fetch` in the browser. The code above them is the same on both. Stop drops the request where it is, which closes its connection: while the model thinks, between two tries, or while a key is being checked.
- `connect` and `trouble`: try a key, read what it opens, and say what is wrong in plain words.
- `choice`: which service, key and model to use, from the settings, the environment and the keys present.
- `conversation`: the agent loop. It sends the user's text, streams the reply, runs each tool call against a `ToolHost`, and loops until the model stops calling tools. Each request starts with `Provider::start`, which runs it on a worker thread on the desktop; the app polls once per frame and runs tool calls on the interface thread, where the document lives.
- `tools`: tool definitions, schema builders for the strict subset, and the validator every tool input passes before it runs.
- `mcp`: the Model Context Protocol server, on stdio or on Streamable HTTP, plus a small client for tests.
- `key`: each service's API key, from its environment variable, the OS keychain or the browser's storage.
- `relay`: the line format for a provider on a server. A site that runs `soliddraft-server` with a key lends its AI to visitors this way (see [docs/web.md](web.md)).

`soliddraft-app`'s `ai` module holds the connected services, the page in Preferences and the assistant panel's picker. The app implements `ToolHost` over its document in `command_tools.rs`, and over the whole app state with its drawing in `app_tools.rs`, and drives the conversation and the MCP endpoint from `chat.rs`.

## Proposals

A proposal is a list of recipe lines plus a one-line summary. A recipe line is one command-layer verb with every reference by name. The sample hole pattern, for example, is two lines:

```json
[
  { "op": "sketch", "plane": "Boss-Extrude1 · End cap", "shapes": [
    { "shape": "circle", "center": [15, 28, 10], "diameter": 9 },
    { "shape": "circle", "center": [105, 28, 10], "diameter": 9 },
    { "shape": "circle", "center": [15, 72, 10], "diameter": 9 },
    { "shape": "circle", "center": [105, 72, 10], "diameter": 9 }
  ]},
  { "op": "cut", "sketch": "previous", "through_all": true, "depth": 10, "flip": false }
]
```

Sketch points are world coordinates on the sketch plane, so the model never converts between frames. A rectangle, circle or slot becomes the same entities, relations and dimensions the sketcher's tools would draw. `previous` names the sketch the nearest earlier line made.

`propose` runs the lines on a scratch copy of the part before anything else. The copy is a fork that shares the part's feature builds, so it builds only what the lines change. A line whose reference does not resolve (a feature, face or edge name that does not exist, a point off the sketch plane, `previous` with no sketch before it) is rejected with the reason, and so is a result that breaks a feature that built before. The model gets the reason back and can fix the lines. An accepted proposal shows as a card with Preview, Apply and Discard. Preview draws the part as it would be after the proposal.

Apply runs the same commands as the ribbon, as one step on the document's undo stack (`soliddraft_model::Document::group_undo` joins the lines' steps into one `Batch` entry, since a later line reads features an earlier line made), and writes a command-log entry with the proposal, the user's prompt and the model id. Features it makes carry the assistant mark in the tree. If any line fails, the part goes back to how it was and nothing is left on the undo stack. The card's Undo button undoes the proposal while its step is the last one; the Edit menu's Undo works as for any other change, and the card then reads as undone.

The assistant can only propose. Its `apply` tool fails unless the user turned on Auto-apply (Tools, Assistant) for the session.

## Manufacturing information

The assistant drives the manufacturing information tools, and rules decide every value it puts on the part. `pmi_recognise`, `pmi_interview` and `pmi_list` read the part and run at once. The assistant relays the interview's questions with their proposals and reasons, and asks the user for what no rule proposes, such as the material.

`pmi_answer`, `pmi_add` and `manufacturing_package` make a card, as `propose` does. `pmi_answer` and `pmi_add` run first on a scratch copy of the part, and the card lists each item they would add, change or remove and each note they would set. Apply makes the change as one undo step, which the card's Undo button undoes. The package card names the STEP, PDF, DXF, CSV and AS9102 workbook files and any part number or revision the user stated; Apply writes them and opens the drawing, as Inspect > Drawing and files does, and leaves nothing to undo. With Auto-apply on, each runs at once. The assistant's `apply` tool cannot write the package without Auto-apply either.

The system prompt tells the assistant to take only the proposals the user accepted and to put only values the user stated. `crates/soliddraft-app/src/pmi/assistant.rs` makes the cards, and `chat.rs` serves the assistant's tools over the whole app, since the package needs the drawing. See [scripted commands](manufacturing-information.md#scripted-commands) for tool availability.

## Fillet refusals

When a fillet radius is too large and the kernel reports a limit, SolidDraft builds a smaller one on the same edges first: 0.01 mm under the limit, or under the smaller limit that such a try states, and at last half of it. A fillet under the limit can still be refused for another reason, so the Fillet form names and offers only a radius that was built. It also names any faces the kernel identified. A refused chamfer names a setback by the same rule. Choose **Apply … mm radius** to check and apply the correction as one undo step. The assistant keeps the current edge picks and checks that the corrected fillet and its downstream features still build. This works for new fillets and edits, with or without a provider key.

## Tools

A request may carry 20 strict tools, so the assistant has the ones it needs and MCP clients have them all. The assistant gets `model_summary` (with the selection), `feature`, `measure`, `measure_entity`, `mass_properties`, `field_mass`, `flat_pattern`, `assembly_mass_properties`, `assembly_bom`, `assembly_parts`, `propose`, `apply` and `run_script` ([code mode](code-mode.md)), and the six manufacturing information tools: `pmi_recognise`, `pmi_interview`, `pmi_answer`, `pmi_add`, `pmi_list` and `manufacturing_package`. The verbs are `sketch`, `extrude`, `cut`, `hole`, `linear_pattern`, `circular_pattern`, `mirror`, `draft`, `fillet`, `chamfer`, `edit_extrude`, `edit_cut`, `edit_hole`, `edit_pattern`, `edit_mirror`, `edit_draft`, `edit_fillet`, `edit_chamfer`, `suppress` and `delete_feature`; `extrude` and `cut` also take an up-to-next or up-to-face end; for the assistant they are the line types inside `propose`. Every tool's name, description and parameters come from the command registry in `commands.rs`, the table the ribbon, the keyboard shortcuts and `soliddraft commands` also read, so a new verb shows up everywhere at once. The parameter schemas sit beside the typed recipe lines in `command_tools.rs`.

`feature` lists the faces and edges a feature made, with positions, planar faces' normals and sketch frames, the two faces each edge joins, and whether the edge is a convex outside edge or a concave inside corner. That is how the model finds "the inside corner" without a selection. For a sketch it also numbers the dimensions.

`mass_properties` calculates a named feature's volume, area and centre of mass, or the
part's without a name, only on request, and `mass_error` says how far off they may be. Normal editing, proposal previews, selection descriptions and `model_summary`
read only previously requested results. Unmeasured summary and proposal quantities are
JSON `null`, not zero; the property panel omits those rows until Inspect › Mass props
is requested. New bodies start unmeasured, while undo can reuse an earlier body's result.

An MCP client gets the same tools, plus each verb as a direct tool, and `rollback`, `undo`, `redo`, `rename`, `rename_plane`, `edit_dimension`, `save` and `open`. Modelling verbs run as one-line proposals, one undo step. Explicit MCP `suppress` and `delete_feature` commands follow the ribbon directly, so a missing downstream reference raises the repair prompt instead of rejecting the edit on a scratch copy. Assistant proposals still reject edits that break previously built features. `rename_plane` changes a datum's display label; `sketch` accepts its current label or its stable `top`, `front` or `right` identity. `edit_dimension` changes a sketch dimension by its number in `feature`. `save` writes the part to a `.dwprt` path without backups or a recent-file entry, and `open` replaces the session's part with a part file, or opens a drawing file with its part.

Every other command the ribbon runs is an MCP tool too, through `AppTools` in `app_tools.rs`: `new_part`, `save_as`, the four exports, `roll_to_end`, `make_drawing`, and the drawing's commands (`drawing_rebuild`, `drawing_section` with a cutting line through a model point, `drawing_projected` and `drawing_detail`, the view display and alignment commands, model items, centre marks, sheets, exports, `drawing_save`, `drawing_delete`). A tool takes by name what the ribbon takes from the selection, and runs the typed command the app's action runs; `model_summary` lists the open drawing's sheets, views and annotations by name and id, with each view's count of exact curves, mesh polylines and approximate curves; a drawing tool takes a view by its id, or by a label no other view has, and refuses a label several views share. Undo and redo work on the drawing while it is the active document, as in the app. A command that needs the window (the camera, the panels, dialogs, the interactive sketcher and drawing canvas tools, the in-app assistant's prompts) has no tool, and its registry row says why: `soliddraft commands --json` prints it as `app_only`, and each row's `undo` says what it does to the undo stacks. `soliddraft run <command> [JSON]` and `soliddraft run --script FILE` run the same tools from a shell or a script; `crates/soliddraft-cli/tests/entry_points.rs` fails a command the app runs that has neither a tool nor a reason.

Entities are named as the interface names them: `Boss-Extrude1` for a feature, `Boss-Extrude1 · End cap` for a face, `Boss-Extrude2 · Edge 5` for an edge. Fillets and chamfers store the persistent reference the document makes for the named edge, so they follow it through rebuilds like any other fillet.

## The API request

This is the request to Claude. [Services](#services) says how the others differ. It follows the current Messages API rules for `claude-opus-5-6`, which are the same as for `claude-opus-5-5`:

- No `thinking` field. Thinking is always on for this model, and `{type: "disabled"}` or a budget returns a 400. Effort is the control: `output_config.effort` is `medium`, the model's default, set explicitly.
- Every tool has `strict: true` and a schema in the strict subset: `additionalProperties: false` on every object, and no `minimum`, `maxLength` or similar keywords, which the API rejects. Bounds such as "radius greater than 0" are checked by the app and stated in the parameter descriptions. No length or coordinate in a command may exceed `MAX_LENGTH_MM` (100,000 mm): the kernel meshes every result, and its time and memory grow with the size of the shape, so a larger size is refused by name before it reaches the kernel. The server says so in its instructions.
- No `tool_choice`. Forced tool use returns a 400 on this model; the system prompt steers the model to `propose`.
- `eager_input_streaming: true` on every tool, so long proposals stream. The server then no longer checks the input, so the app parses each tool input strictly and validates it against the schema before running anything. Input that is not valid JSON goes back to the model as an `INVALID_JSON` error result.
- `fallbacks: "default"` with the beta header `server-side-fallback-2026-07-01`, so a safety refusal is retried on another model by the API instead of failing the chat. The app sends it only to `api.anthropic.com`, not to a proxy set through `ANTHROPIC_BASE_URL`.
- Prompt caching: a breakpoint on the system prompt caches the tool list and the system prompt together (tools render first), and the top-level automatic breakpoint caches the conversation so far. The part summary goes into each user message, after the cached prefix, as a `<model_summary>` block.
- `max_tokens` is 64,000, since thinking counts toward it.

The history only grows. Thinking blocks go back to the API exactly as they came, with their signatures, which the model requires. A turn that fails, is stopped or is refused is removed whole, so no earlier message ever changes. After a mid-reply fallback, only text blocks from before the fallback marker go back, as the API documents.

A refusal (`stop_reason: "refusal"`) runs no tool calls, since a refusal can cut a tool call off mid-input. A reply cut off at `max_tokens` with a tool call in it does not run that call; the model gets an error result saying so.

## Services

Preferences, AI has a card for each service. Connect opens the card, a button opens the page where the service gives keys, and pasting a key is enough: the app checks it at once. The assistant panel's header shows the service and model in use and changes either. With nothing connected, asking the assistant opens the page.

| Card | Format | Models | How a key is checked |
| --- | --- | --- | --- |
| Claude | Messages | `GET /v1/models` | The list refuses a wrong key |
| ChatGPT | Responses | `GET /v1/models`, GPT-5 and later | The list refuses a wrong key |
| Gemini | Interactions | `GET /v1beta/models` | The list refuses a wrong key |
| OpenCode | The one its list names for each model | Go's list first when the key has the Go plan, then Zen's | `GET /go/v1/usage`: 401 is a wrong key, 403 is a good key without Go |
| OpenRouter | Messages | `GET /v1/models`, those with tools | `GET /v1/key` |
| Other | Chat completions | `GET /models`, or a name typed by hand | The list, when there is one |

A key that passes is then tried on the model with one small question that carries nothing of the part, and the app stops listening as soon as the answer starts. One harmless tool goes along, as every real request has tools. That finds what a list cannot, such as an account without credit or a model that cannot use tools. The key is still kept in that case, and the card says what to do. A key that is refused is not kept, and neither is one whose check was cancelled.

An address for Other may lack the `/v1` at its end: the app looks there too and keeps the address that answers. When something answers that is not an AI service, the card says so. A key is not sent to an internet address that starts with `http://`. On the local network it is, and the card warns that others there could read it.

What went wrong is decided by the service's error code, then by the HTTP status. The words of the message count only where neither says it (`trouble.rs`): a rate limit often mentions billing.

The first model is the newest one of a family that suits the work (`first_choices` in `service.rs`): Claude Opus, GPT Astra, Gemini Helium, Kimi on Go. A model that was chosen stays chosen. When the service's list lacks it, the card says so and the model is still used, since services take ids they do not list. The first service connected is the one in use; a later one waits until it is chosen.

Changing the service or the model keeps the conversation. The words, the tool calls and their results go to the new model. Sealed thinking and signatures, which only the old model can read, stay behind. Each call gets a new id of nine letters and digits, since every service has its own rule for them. The conversation also waits while no service is connected. A change to a service that is not in use leaves a running answer alone.

API keys only. Signing in with a Claude or ChatGPT plan is not offered, since their terms do not let other apps do that.

### Formats

A conversation is kept as Messages content blocks. Each format in `formats` writes them as its own request and reads its stream back into them, so tools, proposals and stopping are the same everywhere.

- **Messages** (Claude, OpenRouter, some of OpenCode): only Claude models get `strict`, `eager_input_streaming`, effort and cache breakpoints. OpenRouter also gets `thinking: {type: "adaptive", display: "omitted"}` and `provider: {order: ["anthropic"]}` for a Claude model.
- **Responses** (ChatGPT): OpenAI's newest models need it for tools. `store: false`, so nothing is kept there; the encrypted reasoning items go back as they came. Tools are not `strict`, because strict tools must require every field and these have optional ones. The app checks every input against the same schema.
- **Interactions** (Gemini): what Google recommends for new work. `store: false`; every step goes back as it came, with its signature.
- **Chat completions** (Other, most of OpenCode): what hosted services and local programs have in common. The reader takes a tool call whole or in pieces, with or without an id, and a stream that ends without `[DONE]`. A model's `reasoning_content` goes back with its tool call.

A tool's picture goes to a model that can see. Another model is told there was one, in every format. A reply that was only thinking is not sent back to a chat-completions service, which would refuse it as empty.

OpenCode asks each client to give its own name and to mark a conversation's requests, so the desktop sends `User-Agent: SolidDraft/<version>` and `x-opencode-session`.

### In the browser

The page sends each request straight from the visitor's browser to the service, with the visitor's key. The key is in the browser's storage for the site (`soliddraft-<service>-api-key`), unencrypted, and never goes to the site's own server. The card says so. Any script that runs on the site could read it, so the public site lets the app's page run only its own scripts (`packaging/app-csp.mjs`). Disconnect deletes it.

Claude, ChatGPT, Gemini and OpenRouter answer web pages. OpenCode does not: it answers no preflight on its model addresses (checked on 26 December 2026), so its card says to use the desktop app. An address on the visitor's own computer works when the program allows web pages: LM Studio has a switch for it and Ollama has `OLLAMA_ORIGINS`.

A site that lends its own AI shows as "This site's AI", and answers visitors who have connected nothing. Requests to it carry the visitor's login on the site; requests to a service never do.

### Which one is used

`SOLIDDRAFT_PROVIDER` (`anthropic`, `openai`, `gemini`, `opencode`, `openrouter` or `other`) first, then the one chosen in the app, then the first with a key: Claude, OpenRouter, ChatGPT, Gemini, OpenCode, Other. A service chosen by name does not fall back to another. When a variable decides, the page and the panel's menu say so. `SOLIDDRAFT_MODEL` comes before the model chosen in the app. The choice is saved under `assistant` in `settings.json`, which never holds a key.

## API keys

The key accepted on a card is the key that is used, until the person disconnects. It is kept in the OS keychain (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) under service `soliddraft`, user `<service>-api-key`. When the keychain refuses a key, the key works until the app closes and the card says so. Disconnect deletes the keychain entry.

A service the person has neither connected nor disconnected in the app takes its key from the environment: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `OPENCODE_API_KEY` or `OPENROUTER_API_KEY`. `ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL` and `OPENROUTER_BASE_URL` say where that key goes, and the card names the address. They never change where a key given on a card goes: that one is for the service itself. `assistant.own` in `settings.json` says for each service whether its key was given on its `card` or `kept` with `soliddraft key set`, and `assistant.keyless` says that Other was connected without a key and gets none. `SOLIDDRAFT_OTHER_API_KEY` counts only for an address written into `settings.json` by hand.

Existing Draftwell settings still work. When a SolidDraft config file is absent, the app
reads its counterpart in the old `draftwell` config directory. New settings go into
`soliddraft`; the first save keeps the other sections from the old settings file. Recent
files and the personal material library use the same fallback. An explicit
`SOLIDDRAFT_CONFIG_DIR` isolates the config directory; `DRAFTWELL_CONFIG_DIR` still works
when the new variable is absent.

The other `DRAFTWELL_*` runtime variables remain aliases for the matching
`SOLIDDRAFT_*` variables. A present new variable takes precedence, even when empty.
If a provider has no `soliddraft` keychain entry, the app reads its old `draftwell`
entry. Saving a key writes only `soliddraft`; deleting it removes both entries.

From the command line:

```sh
printf %s "$KEY" | soliddraft key set gemini
soliddraft key status
```

A key given with `soliddraft key set` is used in place of one in the environment, and goes where the `*_BASE_URL` variables send the service's requests, as does a key kept by an earlier version. `soliddraft key status` says where each key comes from and which service and model the assistant uses, without printing a key. `soliddraft key delete gemini` removes the entry, and a key in the environment counts again.

A key goes only to its own service, and a reply that points elsewhere is not followed. It never appears in logs: its type prints as `<redacted>`, and the request header is marked sensitive. The page shows its last four characters. An error that repeats the key is shown without it. `--no-assistant` keeps the assistant off even when a key exists.

## MCP

"Let agents use the open app" in Preferences, AI serves MCP at `http://127.0.0.1:47811/mcp/<key>` while the app is open, and is remembered. Copy beside an agent copies what to tell it and turns this on. `--mcp [PORT]` does the same for one run. The page says so, what Copy gives then leads to that port, and copying does not let agents in for good.

The server is on loopback only, which every program and every account on the computer can reach. So the address ends in a key that is made once for each installation and checked on every request. It is in `agent-key` in the settings folder, which only the person's own account may read; a client may also send it as `Authorization: Bearer <key>`. An agent that comes without it gets a 403 that says what to do, and its light says so for ten minutes. Requests whose `Origin` is not local are refused as well.

| Agent | What Copy gives |
| --- | --- |
| Claude Code | `claude mcp add --scope user --transport http soliddraft http://127.0.0.1:47811/mcp/<key>` |
| Codex | `codex mcp add soliddraft --url http://127.0.0.1:47811/mcp/<key>` |
| Gemini CLI | `gemini mcp add --scope user --transport http soliddraft http://127.0.0.1:47811/mcp/<key>` |
| OpenCode | `opencode mcp add soliddraft --global --url http://127.0.0.1:47811/mcp/<key>` |
| Cursor | The entry to add inside `mcpServers` in `~/.cursor/mcp.json`, with the `url` |
| Claude Desktop | The entry to add inside `mcpServers` in its own config file, which starts `soliddraft-app --agent-link` |

"Copy new file" beside the last two gives the whole file, for one that has no servers yet.

Claude Desktop starts its servers itself, and adds an address only when it can reach it from the internet. `soliddraft-app --agent-link` is therefore a server on stdio that lists the tools and passes each call to the open app. It reads the key from the settings folder, opens no window, and says to open SolidDraft when the app is not there.

The server gives each client a session id at `initialize`. A client that holds its event stream open, or was heard from within a minute, is connected, and its light is on. The id starts with the client's name, so a client that stays open while the app restarts is known again.

The headless command line serves a new part over stdio, or over HTTP with `--http PORT`, at the address it prints, which has the same key as the app's:

```sh
claude mcp add soliddraft -- soliddraft mcp --demo
```

Drawing exports return `accuracy` counts for the paths written and set `approximate`
when the approximate count is nonzero. `method` is `catallax` when the output contains
views and `none` when it contains none. `pinned_revision` is the drawing's short pin.
`view_revisions` lists the distinct saved view digests in the output, and `revision`
gives the full digest when there is exactly one, or `null` otherwise.

## Tests

The assistant tests run without a network or a key. `crates/soliddraft-assistant/tests/services.rs` runs a tool turn on every service against a stand-in, with one recorded stream per format in `tests/streams` written from each service's documentation. `crates/soliddraft-app/tests/ai_settings.rs` connects, switches and disconnects services in the real window, and turns an agent's light on. `ci/browser-ai.mjs` does the same in Chromium, with the page served under its own script policy and from a site behind a login. `MockProvider` encodes scripted replies as real event streams, with empty thinking blocks and signatures as `claude-opus-5-5` sends them, and reads them back through the same parser as the real provider. The assistant exit test, `crates/soliddraft-app/tests/assistant_exit_test.rs`, builds the sample bracket without its fillet, hole pattern and slot, then runs the three example exchanges from text: "Add a fillet to the inside corner, R8", "Add four 9 mm holes on a 90 x 44 pattern" and "Cut a 40 x 12 slot through the flange". Each proposal is previewed, applied (the test checks the volume each one adds or removes, and the command log) and undone. An MCP client then makes the same three changes over HTTP and undoes them. `crates/soliddraft-cli/tests/mcp_stdio.rs` drives the command line over stdio, and the interface test in `exit_test.rs` clicks a proposal card through Preview, Apply and Undo.

No test sees a key from the environment or the keychain, and the assistant's requests stay on this computer. `crates/soliddraft-assistant/src/live.rs` holds that one switch: it is off until a program's own start turns it on, and `tests/live.rs` checks it. With `SOLIDDRAFT_REAL_MODEL_TEST=1` the exit test also runs against a real model, on the service the app would choose, and spends that key's credit; name that test when you set it. `SOLIDDRAFT_RECORD_DIR=dir` saves every real stream to `dir` as a new fixture.
