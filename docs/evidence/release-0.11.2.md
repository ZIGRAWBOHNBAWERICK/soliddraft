# SolidDraft 0.11.2 release qualification

[GitHub prerelease and downloads](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.11.2) · [Public browser app](https://soliddraft.zigrawbohnbawerick.org/app/)

| Source | Tag | Commit |
| --- | --- | --- |
| SolidDraft | `v0.11.2` | `0da4c34fed604875aa15a55fe3797c40fccdcda1` |
| Catallax | `v0.8.0` | `77b931569084b535990b74ab2c0d94b095a375a4` |

0.11.2 makes the Windows installer register `.dwprt` parts and `.dwdrw` drawings, which the 0.11.1 installer did not. It is branched from `v0.11.1` and changes nothing else in the application.

## Changes from 0.11.1

- The `.msi` is built from our copy of cargo-packager 0.11.8's WiX template, `packaging/windows/main.wxs`. The stock template loops over an association's `ext` field, which cargo-packager never sets, so the 0.11.1 MSI had no ProgId or Extension rows. The copy loops over `extensions` and is otherwise unchanged.
- The Windows package job installs the built MSI on the runner. It requires `.dwprt` and `.dwdrw` to open the installed `soliddraft-app.exe` and `.dwasm` to stay unregistered. It then uninstalls the MSI and requires both associations to be gone (`packaging/smoke-windows-associations.ps1`). On the stock template the check failed ([run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50586973399)); with the copy it passed.
- From main: the two P20 rolling-corner tests take two test threads each, so they no longer time out on slower Linux runners.
- On Windows, the precision report test waits up to 300 s for its report. The report took about 120 s on GitHub's slower Windows runners. Linux and macOS keep 90 s.

## Source qualification

- [Hosted CI](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50668118128) on `release/0.11.2` passed on its third attempt:
  - Windows ran 2,964 tests in four jobs, plus the doctests.
  - Linux passed all 8 partitions; the P20 rolling corners took 281 s and 294 s.
  - macOS passed 2,971 tests in 2 shards.
  - Formatting, Clippy, the browser build, the application scenarios, the NIST STEP check and packaging also passed.
- The two earlier attempts failed only on hosted macOS: attempt 1 lost its build runner, and attempt 2 hit the known `sweep_page_twists_the_profile_and_follows_a_guide` failure, a separate follow-up.

## Published files and browser app

- The [publishing run](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/actions/runs/50701988409) produced ten files. All nine entries in `SHA256SUMS` matched their downloaded files. All ten attestations verified against `release.yml`, `refs/tags/v0.11.2` and the SolidDraft commit above.
- Windows, on one Windows 11 PC over Remote Desktop:
  - The downloaded `.msi` matched `SHA256SUMS` and reported as not signed.
  - After installing, `.dwprt` and `.dwdrw` both opened `C:\Program Files\SolidDraft\soliddraft-app.exe`.
  - Opening the bracket part through its association started SolidDraft with that part: 12 features, Rebuild OK, v0.11.2.
  - Uninstalling removed both associations and left nothing else behind.
- `ci/deploy-pages.sh v0.11.2` deployed the tagged browser ZIP to [Pages](https://9ff61e38.soliddraft.pages.dev). The public site reported `0.11.2`, and both parts of the split application module returned HTTP 200.
- `https://sd.zigrawbohnbawerick.org/version` reported `0.11.2` at the SolidDraft commit above.
- The Linux and macOS packages carry no change from 0.11.1 other than the version; they were not opened by hand for this release.

Unsigned builds trigger Windows SmartScreen and macOS Gatekeeper warnings. The [release notes](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.11.2) give the SmartScreen steps and keep the Direct3D 12 GPU preview limitation.
