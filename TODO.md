# TexForge TODO

Last updated 2026-12-09.

## Done (2026-12-09, uncommitted)

Fixes & infrastructure
- [x] Clippy fixed (`approx_constant` error + 7 warnings); `clippy --all-targets -D warnings` is clean.
- [x] CI (`.github/workflows/ci.yml`): clippy, tests on lavapipe (fails if GPU tests skip), headless demo artifact, macOS/Windows builds.
- [x] Unsaved-changes guard on close / New / Open (Save · Discard · Cancel), ● in the window title.
- [x] Resolution change keeps undo history (snapshots are resampled too).
- [x] Undo memory budget (default 1.5 GB, Edit menu, persisted); history size shown in the status bar. Was unbounded: 32 × 192 MB at 4096².
- [x] Autosave every 3 min while dirty → recovery offer on the next start after a crash.
- [x] Project format version check (newer files are refused with a clear message); `#[serde(default)]` for new layer fields.
- [x] Tests: 4 → 21 (project round trip, export + presets, resolution + undo, mask undo, blend modes, symmetry, alphas, raycast, eyedropper sampling, adjustments, undo budget, import, version check).

Painting
- [x] Symmetry X / Y / Z
- [x] Lazy mouse
- [x] Shift+click straight lines
- [x] Eyedropper (I)
- [x] Brush alphas: Square, Spatter, Grunge, Scratches, or any image; rotation, follow stroke, angle/size jitter, scatter

Layers
- [x] Drag to reorder, double-click to rename, Alt+click visibility to solo
- [x] Adjustment layers: hue, saturation, brightness, contrast, roughness/metallic offset (with mask + generators)
- [x] Gradient (height) mask generator
- [x] Import an image as a paint layer (base color / roughness / metallic / height)

Viewport, files & export
- [x] Mipmapped, anisotropic material sampling, seam-safe derivatives
- [x] Wireframe overlay (W)
- [x] Axis views 1 / 3 / 7 (Ctrl = opposite)
- [x] Recent projects; drag & drop meshes and `.tfproj` folders onto the window
- [x] Export dialog: presets (Unreal, Unity, Godot, glTF), map selection, Unity MetallicSmoothness, PNG/TGA, output size

## Needs a human

- [ ] Try the editor UI. The new panels and dialogs compile and their engine side is tested, but nobody has clicked through them yet: layer drag reorder, export window, recovery dialog, eyedropper, lazy mouse.
- [ ] `cargo fmt`: the code doesn't match rustfmt at any width. One big formatting commit (with a `rustfmt.toml`, e.g. `max_width = 130`) then `fmt --check` in CI?
- [ ] Push and check the first CI run (lavapipe package names, macOS/Windows builds).

## Next

Painting
- [ ] Tablet pressure → size / flow
- [ ] Stencils (screen-space image mask)
- [ ] Brush presets (save/load brush settings, including alpha)
- [ ] Fill bucket: fill the UV island / mesh part under the cursor
- [ ] Per-dab flow jitter; spacing relative to jittered size

Layers
- [ ] Merge down / flatten
- [ ] Layer thumbnails
- [ ] Lock layer
- [ ] Layer folders, anchors
- [ ] Blur / sharpen filter layers
- [ ] More generators: AO-based dirt, world-space position, edge with width in world units
- [ ] Image-based fills (triplanar projection), tiling textures
- [ ] Smart materials: save a layer group as a reusable material

Viewport
- [ ] HDRI environments (load .hdr), background blur
- [ ] Viewport shadows / AO
- [ ] 2D UV view with painting
- [ ] Orthographic toggle, frame selection

Files & export
- [ ] EXR export, per-map bit depth
- [ ] Export padding size setting (currently fixed 12 px)
- [ ] Remember export settings per project

Baking & meshes
- [ ] High → low poly baking: AO, curvature, thickness, ID, world normal
- [ ] Texture sets / multiple materials per mesh, UDIMs
- [ ] FBX import
- [ ] BVH for `Mesh::raycast` (linear today: fine for clicks, too slow for per-frame hover)

Engine & quality
- [ ] Profile 4096² painting; avoid full-screen apply/composite per dab batch (dirty rects)
- [ ] Prebuilt release binaries (Linux/macOS/Windows) and a CHANGELOG

Constraint for all of the above: render passes only, `Features::empty()`, default limits (see CLAUDE.md).
