# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

TexForge is a free, open-source GPU 3D texture painter for artists, an alternative to Substance Painter. It is written in Rust with wgpu (WGSL) and egui/eframe. The README holds the feature list, controls, and roadmap.

## Commands

```bash
cargo run --release                                  # editor (src/main.rs → app.rs)
cargo run --release --bin texforge-headless out/     # scripted demo: paints, renders, saves/loads a project, exports to out/
cargo test --release                                 # all tests (tests/integration.rs)
cargo test --release paints_on_loaded_mesh           # single test by name
```

- Linux needs Vulkan drivers. macOS needs nothing extra (Metal).
- GPU tests return early with "no GPU adapter, skipping" when no adapter is found. A passing test therefore doesn't prove the GPU path ran. Check the output.
- The dev profile builds dependencies at `opt-level = 3`. Debug builds are usable, but painting benchmarks belong in `--release`.

## Architecture

The crate is a library (`src/lib.rs`) with two binaries: the egui editor (`main.rs`/`app.rs`) and `headless.rs`. `lib.rs` re-exports `wgpu` from `eframe::egui_wgpu`. Always use `crate::wgpu` / `texforge::wgpu` so that the app, the engine, and egui share one wgpu version. Don't add a separate `wgpu` dependency.

**Data vs. GPU split.** These two sides must be kept in sync by hand:
- `document.rs` holds plain serde data: the `Document` layer stack, `Layer` (with blend mode, fill material, mask generator params, and adjustment settings), `Brush`, and presets. It owns no GPU resources. `LayerKind` is `Paint`, `Fill` or `Adjustment`; the last two are mask-only (`Layer::is_mask_only`). New `Layer` fields need `#[serde(default)]` so older project files still load.
- `engine.rs` (`Engine`) owns every GPU resource: the per-layer textures (`LayerGpu`, keyed by `LayerId`), baked maps, pipelines, and the undo/redo snapshot stacks. It doesn't depend on the UI, which is why it runs headless.
- When you create or duplicate a layer, change `doc` and call the matching `engine` method (`add_layer`, `duplicate_layer`). Layer *properties* (blend mode, opacity, fill params) aren't mirrored. `engine.composite(&doc)` reads them on every composite call.
- To make a layer change undoable (add, delete, duplicate, reorder, property edits), clone `doc.layers` and `doc.selected` first, apply the change, then call `engine.record_layers(&doc, before, selected)`. For a delete, don't call `engine.remove_layer`: `record_layers` moves the orphaned GPU layer into the undo step so it can come back. `remove_layer` frees it for good. In the editor, property edits collect in `layer_edit` and become one step when the mouse is up and no text field has focus; call `commit_layer_edit()` before anything else that pushes history.

**Paint pipeline.** The README describes this in full. The main points:
- One stroke is `begin_stroke` → `stroke_dabs` (repeatable, max `MAX_DABS` per call) → `end_stroke`.
- Passes run in this order: `dab` (UV-space raster of the mesh, projected to screen, accumulating into an R16F stroke mask) → `apply` (the pre-stroke snapshot plus mask × opacity; that snapshot is also the undo entry) → `composite` (layers bottom to top with ping-pong targets; fill layers evaluate their generators from the baked position/normal/curvature maps) → `dilate` (a precomputed nearest-covered-texel lookup pads UV islands).
- Painting projects through the camera captured by the **last `render_viewport` call** (`PaintView`), and uses that render's depth buffer for occlusion. You must render the viewport before painting, as the tests and the headless demo do.
- Undo/redo is one history of `UndoEntry` values: `Pixels` (GPU texture snapshots, never read back to the CPU) and `Layers` (the layer stack, selection, and any GPU layers that exist on only one side). Applying an entry swaps it with the live state. `undo(&mut doc)` / `redo(&mut doc)` update the document's layers and selection and return false when there is nothing to do.
- `set_mesh` / `set_resolution` rebake and resample. The dilation lookup is specific to each mesh and resolution. `set_resolution` also resamples every snapshot in the undo history, so history survives it.
- Undo history is capped by `MAX_UNDO` steps and by `undo_budget` bytes of GPU memory (`trim_history`); the newest step is always kept.
- `Engine::revision` increases on every content change (history push, undo/redo, mesh, resolution). The editor compares it with the value at the last save to find unsaved work; bump it in any new mutating engine method that doesn't go through `push_undo`.
- After dilation, `composite` rebuilds the mip chain of `mat0`/`mat1` (`mip.wgsl`); render into `mat_mips[..][0]`, never into the all-levels `view`.
- The dab pass also binds the brush alpha (`set_brush_alpha`; a 1×1 white texture when unset) and per-dab rotation (`Dab::angle`). Symmetry is evaluated in `fs_dab` by testing each texel's mirror images.

**Shaders.** `src/shaders/*.wgsl` are embedded with `include_str!`. The `shader()` helper in `engine.rs` prepends `common.wgsl` to every module, so shared helpers belong in `common.wgsl` and must not be redefined elsewhere. The `#[repr(C)]` uniform structs at the top of `engine.rs` (`PaintUniform`, `BrushUniform`, `LayerUniform`, …) must match their WGSL counterparts field for field. Pack data into `vec4`-sized arrays to keep the alignment trivial.

**No compute shaders.** Everything is a render pass, and the engine requests only `Features::empty()` with default limits, so it runs on any wgpu backend, software Vulkan included. Keep it that way.

**Texture formats** are the `FMT_*` constants in `engine.rs`. Each paint layer has `A` (RGBA8 color + alpha), `B` (RGBA8 roughness, metallic, and their alphas), `H` (RG16F height + alpha), and an R8 mask. Fill layers store only the mask. The composited material is RGBA16F.

**Other modules:**
- `mesh.rs` loads OBJ and glTF through `Mesh::load`. On load it normalizes the mesh to unit radius, flips V to image convention, applies glTF node transforms, and generates normals and tangents if they're missing. It also computes per-vertex curvature for the generators.
- `project.rs` saves and loads a `.tfproj` folder containing JSON, the mesh, and one PNG per layer texture (16-bit height). It moves layer pixels through `Engine::read_layer` / `write_layer`. `PROJECT_VERSION` is checked on load; bump it and add an upgrade path when the format changes. `import_map` turns an image into paint-layer pixels.
- `alpha.rs` holds brush alphas (built-in procedural stamps, image loading) and a small `Rng` for jitter.
- `export.rs` exports the maps in `ExportSettings::maps` (BaseColor, Roughness, Metallic, ORM, Unity MetallicSmoothness, Height, Normal in OpenGL or DirectX convention) as PNG or TGA at any size. `Preset::apply` sets the maps for Unreal, Unity, Godot and glTF.
- In `app.rs`, the egui editor shares eframe's wgpu device with the engine. The viewport texture is registered as a native egui texture, so no copy is made. Actions that throw away the project (New, Open, Quit) go through `request(Discarding::…)`, which asks about unsaved changes first. Autosaves go to `recovery.tfproj` in eframe's storage directory and are removed on a clean exit.
- CI (`.github/workflows/ci.yml`) runs clippy with `-D warnings` and the tests on lavapipe, and fails if a GPU test skips.
