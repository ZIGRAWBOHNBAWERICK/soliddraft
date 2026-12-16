# SolidDraft 0.10.0 release qualification

[GitHub prerelease and downloads](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.10.0) · [Public browser app](https://soliddraft.zigrawbohnbawerick.org/app/)

| Source | Tag | Commit |
| --- | --- | --- |
| SolidDraft | `v0.10.0` | `e8780ff35a4953235151b0cfab29740783645fe4` |
| Catallax | `v0.7.0` | `b24bbee1d2ae246b490920e523fd82c1fedf8e4b` |

## Source qualification

- Linux x86_64 and macOS passed formatting, Clippy with warnings denied, the default workspace test suites (2,818 and 2,821 tests respectively), and doctests. [Hosted CI](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/49498332082) and the [release dry run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/49498330876) passed.
- The STEP admission test uses ABC fixture `00000030`. The previous fixture completes below the old 100-million-unit cap with this kernel. The replacement still exceeds the cap and exercises the same open and cancellation assertions on both platforms.
- The explicitly ignored near-zero crossing-pipes case hit its 30-second guard in three runs at the previous kernel pin and three at `v0.7.0`, on the same Linux host and profile. The two extreme-scale origin replay cases passed. The guard and assertions were not changed; this release does not qualify the near-zero case.

## Published files and browser app

- The [publishing run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/49800001590) produced eight files. All seven entries in `SHA256SUMS` matched their downloaded files. All eight attestations verified against `release.yml`, `refs/tags/v0.10.0`, and the SolidDraft commit above.
- In an Ubuntu 24.04 container, the downloaded `.deb` installed as `0.10.0`, registered `.dwprt` and `.dwdrw`, and opened a part and a drawing. Some saved drawing views showed a rebuild warning. The downloaded AppImage opened and rendered the part.
- The downloaded universal DMG passed eight headless LaunchServices document opens on an Apple silicon Mac: part and drawing, cold and warm, on native arm64 and translated x86_64. The warm opens reused the running process. The app reported the ten-feature bracket and its one-sheet, four-view drawing; the system log confirmed the corresponding Open Documents events. This checked OS delivery and document state, not Finder interaction or pixels.
- The [public Pages deployment](https://dc64957f.soliddraft.pages.dev) uses the tagged browser ZIP. The first deployment blocked the kernel's blob-backed worker; the fix permits `worker-src 'self' blob:` only under `/app/*`. The landing page policy and all other app directives stayed unchanged. In signed-out Chromium the public site reported `0.10.0`, returned HTTP 200 for the compressed WASM, and opened `bracket.dwprt` with 2,328 rendered triangles and no pending rebuild.

There are no Windows packages. Unsigned builds may trigger macOS Gatekeeper warnings. The [release notes](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.10.0) list the measured feature operations that still miss the one-second click budget.
