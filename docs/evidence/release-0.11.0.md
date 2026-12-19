# SolidDraft 0.11.0 release qualification

[GitHub prerelease and downloads](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.11.0) · [Public browser app](https://soliddraft.zigrawbohnbawerick.org/app/)

| Source | Tag | Commit |
| --- | --- | --- |
| SolidDraft | `v0.11.0` | `1513b406da28015cc692b57b492342fb02c48652` |
| Catallax | `v0.8.0` | `77b931569084b535990b74ab2c0d94b095a375a4` |

## Source qualification

- Catallax `v0.8.0` differs from the previous pin `522948f6445024bb74070f368d19ea4a6e529a74` only in version numbers, its lockfile, the roadmap and release records. No acceptance expectation changed.
- Linux x86_64 and macOS passed formatting, Clippy with warnings denied, the default workspace test suites (2,968 and 2,971 tests respectively), doctests and the application scenarios. [Hosted CI](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50444139777) and the [release dry run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50444203369) passed.
- The explicitly ignored near-zero crossing-pipes case hit its 30-second guard again; the two extreme-scale origin replay cases passed. The guard and assertions were not changed; this release does not qualify the near-zero case.

## Published files and browser app

- The [publishing run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50455220383) produced eight files. All seven entries in `SHA256SUMS` matched their downloaded files. All eight attestations verified against `release.yml`, `refs/tags/v0.11.0`, and the SolidDraft commit above.
- In an Ubuntu 24.04 container, the downloaded `.deb` installed as `solid-draft` `0.11.0`, registered `.dwprt` and `.dwdrw` for its desktop entry, and opened a part and a drawing. Some saved drawing views showed a rebuild warning. The downloaded AppImage opened the same part and drawing.
- The downloaded universal DMG passed eight headless LaunchServices document opens on an Apple silicon Mac: part and drawing, with the app closed and running, on native arm64 and translated x86_64. The opens with the app running reused the running process. The app reported the ten-feature bracket and its active drawing. The Mac's screen was locked, so this checked OS delivery and document state, not Finder interaction or pixels.
- The gzipped application module is 27.5 MB, over the 25 MiB Pages asset limit. `ci/deploy-pages.sh` now serves it as two parts and joins them in the loader before decompressing. The [public Pages deployment](https://dd8edeb9.soliddraft.pages.dev) uses the tagged browser ZIP. In signed-out Chromium the public site reported `0.11.0`, returned HTTP 200 for both module parts, and opened `bracket.dwprt` with 2,328 rendered triangles and no pending rebuild.
- `https://sd.zigrawbohnbawerick.org/version` reported `0.11.0` at the SolidDraft commit above.

There are no Windows packages. Unsigned builds may trigger macOS Gatekeeper warnings. The [release notes](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.11.0) list the measured feature operations that still miss the one-second click budget and the phase 6 limits.
