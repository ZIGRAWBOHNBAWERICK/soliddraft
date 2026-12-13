#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || ! $1 =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'Usage: bash ci/deploy-pages.sh vX.Y.Z' >&2
  exit 2
fi

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
repo=ZIGRAWBOHNBAWERICK/soliddraft
forge=${GH_CLI:-gh}
version=${1#v}
: "${CLOUDFLARE_ACCOUNT_ID:?Set the account ID for the SolidDraft Pages project}"

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
prerelease=$("$forge" api "repos/$repo/releases/tags/$1" --jq 'select(.draft == false) | .prerelease')
[[ $prerelease == true || $prerelease == false ]]
"$forge" release download "$1" --repo "$repo" --pattern "soliddraft-$version-web.zip" --dir "$scratch"
unzip -q "$scratch/soliddraft-$version-web.zip" -d "$scratch/web"

# The same site and assistant-free browser zip as GitHub Pages, hosted at / and /app/.
(
  cd "$root"
  SITE_BASE=/ VITE_SOLIDDRAFT_CLOUDFLARE=true VITE_SOLIDDRAFT_VERSION="$version" \
    VITE_SOLIDDRAFT_PRERELEASE="$prerelease" bash packaging/pages-payload.sh "$scratch/web"
)
payload=$root/site/app/dist/pages
headers=$payload/_headers
# GitHub Pages ignores _headers. Cloudflare applies the landing-page CSP to app/
# too, so restore the same policy there with WebAssembly compilation enabled.
app_csp=$(sed -n "/^  Content-Security-Policy: /s/script-src /script-src 'wasm-unsafe-eval' /p" "$headers")
[[ -n $app_csp ]]
printf '\n/app/*\n  ! Content-Security-Policy\n%s\n' "$app_csp" >> "$headers"
# Pages caps each stored asset at 25 MiB and recompresses .wasm responses.
# Serve oversized modules as gzip files and stream-decode them in the Trunk glue.
limit=$((25 * 1024 * 1024))
while IFS= read -r -d '' wasm; do
  gzip -n -c "$wasm" > "$wasm.gz"
  if (( $(wc -c < "$wasm.gz") > limit )); then
    printf '%s exceeds the Cloudflare Pages asset limit even after gzip\n' "${wasm#"$payload"}" >&2
    exit 1
  fi
  node --input-type=module - "$wasm" "$payload/app/index.html" <<'JS'
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
const [wasm, html] = process.argv.slice(2);
const name = basename(wasm);
const glue = wasm.replace(/_bg\.wasm$/, ".js");
const fetch = "module_or_path = fetch(module_or_path);";
const source = readFileSync(glue, "utf8");
if (source.split(fetch).length !== 2) throw new Error(`Unexpected Trunk loader: ${glue}`);
writeFileSync(glue, source.replace(fetch, `
        const response = await globalThis.fetch(new URL(${JSON.stringify(`./${name}.gz`)}, import.meta.url));
        if (!response.ok) throw new Error(\`WASM download failed: HTTP \${response.status}\`);
        module_or_path = new Response(response.body.pipeThrough(new DecompressionStream("gzip")), {
            headers: {"Content-Type": "application/wasm"},
        });`));
// Keep Trunk's preload integrity checks valid after changing the two resources.
const index = readFileSync(html, "utf8");
const files = new Map([[name, `${wasm}.gz`], [basename(glue), glue]]);
writeFileSync(html, index.replace(/<link\b[^>]+>/g, (link) => {
    const href = link.match(/\bhref="\.\/([^"]+)"/)?.[1];
    const path = files.get(href);
    if (!path) return link;
    if (href === name) {
        link = link.replace(`href="./${name}"`, `href="./${name}.gz"`)
            .replace('type="application/wasm"', 'type="application/gzip"');
    }
    return link.replace(/integrity="(sha256|sha384|sha512)-[^"]+"/, (_, algorithm) =>
        `integrity="${algorithm}-${createHash(algorithm).update(readFileSync(path)).digest("base64")}"`);
}));
JS
  rm "$wasm"
done < <(find "$payload/app" -type f -name '*.wasm' -size "+${limit}c" -print0)

(
  cd "$scratch"
  npx --yes wrangler@4.173.1 pages deploy "$payload" \
    --project-name soliddraft --branch main --commit-dirty=true
)
