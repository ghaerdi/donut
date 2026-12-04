# vice-donut

A spinning donut made of 28,000 particles, rendered with
[GPUI](https://github.com/zed-industries/zed), in a 1986 Miami palette.

![vice-donut demo](docs/demo.gif)

The loop above is recorded from the running app. The still below comes from
`headless-check.sh`, which captures one frame from an X11 window that GPUI
painted under Xvfb and lavapipe.

![vice-donut](docs/vice-donut.png)

## What is drawn

The donut is a particle field, not a solid torus. 28,000 points are distributed
over the torus surface with area-weighted sampling, lit per point (magenta key,
cyan rim, warm fill), coloured from a cyclic Vice City ramp, and blended as tiny
dots. The hole is left open.

The torus mesh is depth-only. It rasterises into the depth buffer to hide the far
half of the tube and writes no colour, so every coloured pixel comes from a
particle. Before the particles are drawn, the depth-masked tube region is
darkened to the background. That keeps the gaps between particles black, so the
ring reads as a ring and not as a glowing ball. The hole has no depth, so it
stays open.

Motion is analytic. The torus spins at 1.35 rad/s, tilts and wobbles. Every
particle drifts in `(u, v)` and twinkles. 380 dust motes orbit it and 180
sparks or embers fly off the surface. Nothing integrates state, so a frozen
frame is reproducible.

The backdrop is a solid `NIGHT` field, a near-black indigo, with bloom,
scanlines and ordered dithering. There is no sky, sun, grid, stars or floor.

The lineage is the classic ASCII donut: sample a torus densely enough and the
samples read as a surface. The torus only exists in the depth pass; the visible
donut is the particle field.

## The GPUI pin

`gpui` and `gpui_platform` are git dependencies pinned to:

```
610ea4b8de1c6e887f03563f067278002f41256e
```

That is the commit of the zed v1.30.2 release tag. The crates.io `gpui` 0.2.2 is
a stale snapshot of a different tree, and a branch would move the framework under
the demo, so the release-tag commit is the pin. Both crates carry the same rev.
On Linux the windowing backends live in `gpui_platform` and are off by default,
so they are enabled explicitly:

```toml
gpui = { git = "https://github.com/zed-industries/zed", rev = "610ea4b8…", default-features = false }
gpui_platform = { git = "https://github.com/zed-industries/zed", rev = "610ea4b8…", default-features = false, features = ["wayland", "x11"] }
```

`Cargo.lock` is committed so the transitive resolution is pinned too.

## Build and run

The environment is defined in `devenv.nix` and requires
[devenv](https://devenv.sh).

```sh
devenv shell cargo build --release
devenv shell ./target/release/vice-donut
```

The shell pins nixpkgs to the host's revision. Its glibc must be at least as new
as the one the system Vulkan and EGL drivers were built against, or the wgpu
loader cannot dlopen them and the window never gets a surface. The shell also
provides the compiler, `pkg-config`, the graphics loader libraries, and DejaVu
Sans Mono with a fontconf so the HUD resolves.

### Hybrid-GPU machines

On a hybrid-GPU host, GPUI's adapter sort may prefer the discrete GPU while the
compositor runs on the integrated one. The discrete present path then runs the
window at a few fps even when composition is fast. Force the GPU the compositor
is using:

```sh
devenv shell env ZED_DEVICE_ID=0x150e ./target/release/vice-donut
```

`0x150e` is the Radeon 890M on the development machine. Find the right `device`
for another machine with `RUST_LOG=gpui_wgpu=info`; the line `Selected GPU` names
the adapter. On a single-GPU machine the filter is unnecessary.

The window is 1280x800 logical. On a tiling compositor it is tiled; closing the
window exits.

## Controls

Click the window, or press C, to enter capture mode. The window goes fullscreen
so the pointer cannot leave it on a single-output host, and the cursor becomes a
crosshair.

While captured, horizontal pointer motion steers the donut around world Y and
vertical motion steers it around world X. The donut follows the pointer with a
soft spring, and the automatic spin keeps running underneath.

Click again, press C, or press Escape to release capture, leave fullscreen, and
return to the plain auto-spinning view.

GPUI v1.30.2 does not expose relative pointer lock. Fullscreen is the confinement
mechanism, and the cursor stays visible as a crosshair. A true invisible,
infinitely rotating pointer would require adding `zwp_pointer_constraints_v1` and
`zwp_relative_pointer_v1` to GPUI's Wayland client; this project deliberately
does not fork the framework for that.

The interaction is exercised end to end under Xvfb. C engages capture, moving the
pointer to the top-right produces yaw 2.612 and pitch 0.680, and Escape releases.
The run's stats are in `docs/capture-run.json`. This is the capture-mode frame
from that run:

![capture mode](docs/vice-donut-rotated.png)

### Knobs

| Variable or flag        | Meaning                                      |
| ----------------------- | -------------------------------------------- |
| `--t SECONDS`, `VICE_T` | Freeze the scene at a deterministic time.    |
| `VICE_RUN_SECS`         | Quit after N seconds.                        |
| `VICE_WINDOW=WxH`       | Logical window size (default 1280x800).      |
| `VICE_RENDER_SCALE`     | Internal pixels per device pixel, 0.25..2.0. |
| `VICE_STATS_PATH`       | Write the run-stats JSON here.               |
| `VICE_PROFILE=1`        | Print per-phase compose timings at exit.     |
| `--help`                | Print the full list.                         |

Without `VICE_RENDER_SCALE`, the live renderer targets 700,000 internal pixels
(`PIXEL_BUDGET` in `src/scene.rs`), which keeps the tiled 4K window smooth.
`headless-check.sh` forces scale 1.0 so the documentation frame is captured at
the full 1280x800. The scene is a CPU raster, so the pixel budget, not the
particle count, is the first performance lever.

## Deterministic capture

```sh
./headless-check.sh
```

The harness re-execs inside `devenv shell`, starts its own Xvfb display, sets
lavapipe as the only Vulkan ICD, and unsets `WAYLAND_DISPLAY`. GPUI prefers
Wayland whenever it is set, which would leave Xvfb empty. It waits for the app's
X11 window, captures that window rather than the X root, and retries until the
PNG has real pixel variance. It writes `docs/vice-donut.png` and
`docs/last-run.json`.

Two runs of the same build produce a byte-identical PNG:

```
md5  a331a37dd867d90329fc6aec67c2ef7b  docs/vice-donut.png
1280x800, 66,245 colours, sd=0.0837833, 423,497 bytes
```

The design makes that repeatable. The pose is a function of `t`, a frozen frame
prints the pose instead of a live fps, particle generation is seeded, the
parallel particle computation preserves its input order, bloom and post are
deterministic, and the PNG is stripped of metadata.

## Performance

Measured on the development machine:

- Headless, lavapipe and Xvfb, 1280x800 window and buffer, 28k particles: 155
  frames in 5.01 s, 30.9 fps average, compose 23.6 ms on the final frame
  (`docs/last-run.json`), blit 0.5 ms. The host is shared, so the average moves
  with load; compose is the more stable number. The per-particle
  surface and lighting loop is the largest phase now that the background passes
  are gone. Run `VICE_PROFILE=1` to see the split. The particle math runs on a
  six-worker rayon pool while the dot writes stay in a deterministic order.
- Real session, niri, forced Radeon 890M, 1781x1135 logical on a 4K 2x output,
  1048x668 buffer, 28k particles: compose 19.9 ms, blit 1.0 ms. The 4K column is
  8.1 M device pixels; the internal buffer is capped by the pixel budget. Overall
  fps on the shared host is dominated by present and compositor scheduling and
  ranged from 8 to 25 fps across runs. The app controls compose time, and these
  are the numbers it reports, not a headless estimate.
- The default NVIDIA adapter is much slower on the development machine. The
  `ZED_DEVICE_ID` command above is the working configuration. The app prints the
  adapter only with `RUST_LOG=gpui_wgpu=info`.

## Layout

| File                        | What lives there                                                    |
| --------------------------- | ------------------------------------------------------------------- |
| `src/main.rs`               | window, frame clock, HUD, pointer capture, CLI and env knobs, stats |
| `src/scene.rs`              | camera, solid clear, aura, compose order, blit                      |
| `src/torus.rs`              | torus mesh, depth-only rasteriser, surface sampling, pose           |
| `src/particles.rs`          | 28k surface particles, dust, sparks, per-point shading              |
| `src/raster.rs`             | BGRA framebuffer, depth-tested blend and add, bloom and post        |
| `src/palette.rs`            | Vice City palette and gradient helpers                              |
| `src/math.rs`               | vectors, rotation matrices, pinhole camera                          |
| `headless-check.sh`         | deterministic capture and its gates                                 |
| `devenv.nix`, `devenv.yaml` | pinned toolchain, graphics stack, fontconf, capture tools           |

## Tests and checks

```sh
devenv shell cargo test --release   # 27 tests
devenv shell cargo fmt --check
devenv shell cargo build --release
./headless-check.sh                 # real frame and content gate
```

The tests cover projection and camera basis, torus geometry and winding,
deterministic particle generation, pointer-to-view clamping, palette and gradient
ranges, framebuffer depth behaviour, and the CLI and window parsers.

## Limitations

- The renderer is CPU-only. There are no compute shaders and no GPU particle
  system. The 28k particles are a deliberate budget, not a hardware limit.
- The window is a normal toplevel. On a tiling compositor it is tiled. Use the
  compositor's fullscreen key if you want the scene edge to edge.
- The `ZED_DEVICE_ID` value in the run command is specific to the development
  machine's Radeon 890M. It is documented rather than baked into the binary.
