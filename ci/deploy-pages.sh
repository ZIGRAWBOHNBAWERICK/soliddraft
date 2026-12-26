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
# Allow WebAssembly compilation and the blob-backed kernel worker only in /app/. The app also
# sends a visitor's requests straight to the AI service they connect, which may be at any
# address or on their own computer.
app_csp=$(sed -n "/^  Content-Security-Policy: /{
  s/script-src /script-src 'wasm-unsafe-eval' /
  s/connect-src 'self'/connect-src 'self' https: http:\/\/localhost:* http:\/\/127.0.0.1:*/
  p
}" "$headers")
[[ $app_csp == *wasm-unsafe-eval* && $app_csp == *'http://localhost:*'* ]]
printf '\n/app/*\n  ! Content-Security-Policy\n%s\n' "${app_csp%;}; worker-src 'self' blob:" >> "$headers"
# Pages caps each stored asset at 25 MiB and recompresses .wasm responses.
# Serve oversized modules as gzip files, split into parts below the limit when the
# compressed module is still larger, and stream-decode them in the Trunk glue.
limit=$((25 * 1024 * 1024))
while IFS= read -r -d '' wasm; do
  gzip -n -c "$wasm" > "$scratch/module.gz"
  if (( $(wc -c < "$scratch/module.gz") > limit )); then
    split -b "$((limit - 1024 * 1024))" -d -a 1 --additional-suffix=.gz "$scratch/module.gz" "$wasm."
    rm "$scratch/module.gz"
  else
    mv "$scratch/module.gz" "$wasm.gz"
  fi
  parts=()
  for part in "$wasm".gz "$wasm".[0-9].gz; do
    [[ -f $part ]] && parts+=("$part")
  done
  node --input-type=module - "$wasm" "$payload/app/index.html" "${parts[@]}" <<'JS'
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
const [wasm, html, ...parts] = process.argv.slice(2);
const name = basename(wasm);
const urls = parts.map((part) => `./${basename(part)}`);
const fetch = "module_or_path = fetch(module_or_path);";
// The loader is the script that fetches the module. Its hash need not be the module's.
const loaders = readdirSync(dirname(wasm)).filter((file) => file.endsWith(".js"))
    .map((file) => join(dirname(wasm), file))
    .filter((file) => readFileSync(file, "utf8").includes(fetch));
if (loaders.length !== 1) throw new Error(`Expected one Trunk loader beside ${name}, found: ${loaders}`);
const [glue] = loaders;
const source = readFileSync(glue, "utf8");
if (source.split(fetch).length !== 2) throw new Error(`Unexpected Trunk loader: ${glue}`);
writeFileSync(glue, source.replace(fetch, `
        const responses = await Promise.all(${JSON.stringify(urls)}.map((part) => globalThis.fetch(new URL(part, import.meta.url))));
        const failed = responses.find((response) => !response.ok);
        if (failed) throw new Error(\`WASM download failed: HTTP \${failed.status}\`);
        const compressed = responses.length === 1 ? responses[0].body
            : new Blob(await Promise.all(responses.map((response) => response.blob()))).stream();
        module_or_path = new Response(compressed.pipeThrough(new DecompressionStream("gzip")), {
            headers: {"Content-Type": "application/wasm"},
        });`));
// Keep Trunk's preload integrity checks valid after changing the two resources.
const index = readFileSync(html, "utf8");
const files = new Map([[name, parts[0]], [basename(glue), glue]]);
writeFileSync(html, index.replace(/<link\b[^>]+>/g, (link) => {
    const href = link.match(/\bhref="\.\/([^"]+)"/)?.[1];
    const path = files.get(href);
    if (!path) return link;
    if (href === name) {
        // Chrome failed the loader's fetch of a split module's preloaded first part.
        if (urls.length > 1) return "";
        link = link.replace(`href="./${name}"`, `href="${urls[0]}"`)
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
