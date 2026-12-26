# Pictures and videos

**File > Export picture or video** (also in the command search, from the Motion panel's **Export a motion clip** button, and `export_render` for scripts and MCP clients) draws the open part or assembly into a file. It uses the window's own renderer on a texture, so the file may have any size and camera and nothing of the window itself is recorded. The display mode, lighting, section view and appearances are the window's; the grid, planes and selection are left out, and a dark background is replaced by the light one.

| Export | What it is | File |
|---|---|---|
| Picture | one picture, 1920 x 1080 unless another size is chosen | `.png` |
| Turntable | the model once round in 6 seconds, 30 pictures a second: 180 pictures 2° apart | `.mp4`, or `.zip` of PNG pictures |
| Motion clip | the assembly's [timeline](assemblies.md), every picture from `place_at`: a 7 second timeline is 210 pictures | the same |

*Fit the model to the picture* moves the camera along its view until the model, over the whole motion for a clip, fills the picture. Turned off, the camera is the window's. A timeline with camera keys moves the camera itself.

An export runs beside the window with its progress and a Cancel. A file made from a model that is behind is named in the view's banner, and Update makes it again from the same camera unless it was changed since (see [Views that are behind](assemblies.md#views-that-are-behind)). The code is `crates/soliddraft-app/src/renders/`.

## Video

MP4 with H.264, encoded by the system's own encoder, in `crates/soliddraft-video/`:

| Where | Encoder |
|---|---|
| Windows | Media Foundation |
| macOS | VideoToolbox |
| browser | WebCodecs |
| Linux | Cisco's OpenH264 binary, downloaded from Cisco by the user's computer |

SolidDraft ships no encoder. Linux has none that can be counted on, and Cisco's patent licence covers only the binary Cisco distributes, so the export window offers to download it, says Cisco's terms, and lets the user turn it off or remove it (see [THIRD-PARTY.md](../THIRD-PARTY.md)). It is kept in `~/.local/share/soliddraft/openh264/`. Without it, or in a browser with no H.264 encoder, the same pictures can be written as PNG files in a zip.

## Commands

`export_render` takes `path` and optionally `kind` (`picture`, `turntable`, `clip`), `width`, `height`, `seconds` (a turntable's), `time` (a picture or a turntable of the assembly as its timeline has it at that second; a clip takes none), `camera` (`target`, `distance`, `yaw`, `pitch`, `orthographic`) and `fit`. The file is written before it answers.
