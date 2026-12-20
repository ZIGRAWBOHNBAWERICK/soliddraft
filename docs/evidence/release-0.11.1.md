# SolidDraft 0.11.1 release qualification

[GitHub prerelease and downloads](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.11.1) · [Public browser app](https://soliddraft.zigrawbohnbawerick.org/app/)

| Source | Tag | Commit |
| --- | --- | --- |
| SolidDraft | `v0.11.1` | `61be506a7f7f3440d8ded74193a1976ba44a82d1` |
| Catallax | `v0.8.0` | `77b931569084b535990b74ab2c0d94b095a375a4` |

0.11.1 adds an unsigned Windows x86_64 installer and portable zip to 0.11.0, with the Windows fixes its tests required. The Catallax pin is unchanged.

## Source qualification

- [Hosted CI](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50559992226) on `release/0.11.1` passed on its second attempt. Release branches now build and test Windows.
  - Windows ran the workspace tests in four jobs: 2,964 tests passed, plus the doctests.
  - Linux passed its 8 partitions and macOS its 2 shards.
  - Formatting, Clippy, the browser build, the application scenarios, the NIST STEP check and packaging also passed.
- The first attempt failed only in tests the rerun passed:
  - Linux timed out on `p20_rolling_corners_at_a_tangent_wall_take_a_later_bore` and `p20_rolling_corners_off_square_by_solver_residue_take_a_later_bore` at the 600 s limit. Main's run [50469698884](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50469698884) timed out on the same two tests. On the rerun they passed in 436 s and 456 s.
  - macOS failed `sweep_page_twists_the_profile_and_follows_a_guide`, which passed on the rerun.
  - Both are separate follow-ups.
- Windows tests found genuine Windows faults, now fixed:
  - Direct3D 12's FXC compiler cannot build the GPU preview mesher, and wgpu's errors from that panicked the app at start. The app now keeps the CPU preview there. The release notes state the limitation; Vulkan keeps the GPU preview.
  - Documents and Pack and Go zips saved on Windows had different bytes from Linux and macOS. They now carry Unix attributes on every system.
  - A Pack and Go zip report named entries with backslashes. It now uses the entry names stored in the zip.
- Windows gets a 30-minute per-test hang guard because it renders on Direct3D 12's software adapter. Linux and macOS keep ten minutes. No assertion changed.

## Published files and browser app

- The [publishing run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50577937308) produced ten files.
  - All nine entries in `SHA256SUMS` matched their downloaded files.
  - All ten attestations verified against `release.yml`, `refs/tags/v0.11.1` and the SolidDraft commit above.
- In an Ubuntu 24.04 container, the downloaded `.deb`:
  - installed as `solid-draft` `0.11.1`;
  - mapped `.dwprt` and `.dwdrw` to its desktop entry;
  - opened the bracket part (12 features, Rebuild OK) and a drawing. The drawing showed the saved-view rebuild warning already seen in 0.11.0.
- Windows, on one Windows 11 PC over Remote Desktop:
  - The downloaded `.msi` matched `SHA256SUMS`, reported as not signed, and installed per machine under Program Files.
  - Started with a part as its argument, SolidDraft opened the bracket with 12 features and turned on the GPU preview on Vulkan.
  - It closed when asked, and uninstalling left nothing behind.
  - The installer registers no file types. cargo-packager 0.11.8's WiX template reads an `ext` field that its configuration names `extensions`, so the MSI has no ProgId or Extension rows. The published notes were corrected to say so and to tell Windows users to open files with File > Open or by dragging them onto the window. The attached `release-notes.md` keeps the original wording.
  - The first window appeared about two minutes after launch on that PC. This is a separate follow-up.
- The universal DMG was not checked on a Mac: the test Mac was offline.
- `ci/deploy-pages.sh v0.11.1` deployed the tagged browser ZIP to [Pages](https://58ea90d1.soliddraft.pages.dev).
  - In a signed-out headless Chromium, the public site reported `0.11.1` and the app at `/app/` showed v0.11.1.
  - Both parts of the split application module returned HTTP 200.
- `https://sd.zigrawbohnbawerick.org/version` reported `0.11.1` at the SolidDraft commit above.

Unsigned builds trigger Windows SmartScreen and macOS Gatekeeper warnings. The [release notes](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.11.1) give the SmartScreen steps and list the measured feature operations that still miss the one-second click budget.
