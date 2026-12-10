# TexForge TODO

Last updated 2026-12-11.

## Done

2026-12-09 (commit e20c95e): CI, clippy, unsaved-changes guard, autosave/recovery, undo
memory budget, symmetry, lazy mouse, eyedropper, brush alphas, adjustment layers, image
import, mipmapped viewport sampling, export presets dialog, 21 tests.

2026-12-11 (8 feature branches merged into main, 115 tests):
- [x] Brush: presets (8 built-ins + user), pen pressure → size/flow, flow jitter, spacing
      relative to jittered size, stencils, clone tool
- [x] Polygon fill (triangle / mesh part / UV island / whole mesh, rectangle drag, hover
      highlight); BVH for `Mesh::raycast`; per-face element and UV-island ids
- [x] Layers: merge down, flatten, lock, thumbnails, folders, blur/sharpen filter layers
- [x] Image-based fills (UV tiling or triplanar), procedural fills, smart materials (`.tfmat`,
      6 built-ins), material browser
- [x] AO and thickness bakes (chunked, saved with the project); generators: AO dirt,
      thickness, world gradient, edge wear in world units, light; baked AO in the viewport
      and in exports
- [x] Viewport: HDRI (built-ins + .hdr/.exr), env background with blur, shadows, SSAO, tone
      mapping, orthographic camera, frame mesh / frame cursor, FOV
- [x] Export templates (any channel packing, JSON user templates), EXR, 16-bit PNG, padding
      setting, export settings per project, binary FBX import, reload mesh,
      `texforge-export` CLI
- [x] 2D UV view with painting, 3D / 2D / split layouts

## Needs a human

Nobody has clicked through any of the new UI. Engine-side behavior is covered by tests; the
panels and shortcuts only compile and survive a 20 s launch under Xvfb.

- [ ] Brush: preset save/delete/reload across a restart; a real pen (pressure via
      `Touch.force` is untested on hardware); stencil overlay vs. actual masking with tile
      and rotation; clone source marker and "Aligned".
- [ ] Polygon fill (G): each mode, hover highlight colors, Ctrl+Z, rectangle drag with hidden
      faces skipped on/off, speed on a large mesh.
- [ ] Layers: padlock + "layer is locked" status, thumbnail refresh, folder arrow/indent and
      drag into/out of folders, Merge down / Flatten buttons and their undo, filter sliders
      (Radius max 40 may feel weak at low resolution).
- [ ] Materials window: Images & patterns section (Load…, live slider updates), save a smart
      material, restart, apply it, undo it; save/reopen a project with an image fill.
- [ ] Bake window: auto bake on launch/New/Open/mesh change without stutter at 4096²,
      progress and Cancel, generator "needs bake" hints, reopened projects don't rebake.
- [ ] Viewport: Display panel sections, Load HDRI…, keys 5 and Shift+F, shadow acne on a real
      model, SSAO strength, painting in ortho with the env background on.
- [ ] Export window: template picker, custom template editing, per-map bit depth, padding,
      EXR opened in another tool, settings restored after reopen, FBX drop/pick, Reload mesh.
- [ ] 2D view: split layout width/resizing, brush circle size vs. dab size, eyedropper,
      layer-mask mode, toolbar on narrow windows.
- [ ] `cargo fmt`: the code doesn't match rustfmt at any width. One big formatting commit
      (with a `rustfmt.toml`, e.g. `max_width = 130`) then `fmt --check` in CI?
- [ ] Push and watch CI (new deps: `fbxcel`, `exr`; macOS/Windows builds).

## Known limits of what was built

- Clone and stencils don't work in the 2D view (both are defined in 3D screen space).
- Folders don't nest; non-Normal folder blend modes are approximate for multi-layer groups.
- Merge down needs a paint layer below.
- Thickness bake is approximate for meshes with holes; the Light generator casts no shadows.
- FBX: binary 7.x only, no pivots/offsets. "Reload mesh" re-reads the project's own copy
  once saved.
- Smart materials exclude paint layers and hand-painted masks.
- Fill layers have no normal-map channel (normals come from height).
- `headless.rs` doesn't exercise any of the new features.

## Next

Painting
- [ ] Smudge tool (needs per-dab feedback passes)
- [ ] Clone / stencil in the 2D view

Layers
- [ ] Nested folders, anchors
- [ ] Normal-map channel in the composite (image fills, painting)

Viewport
- [ ] Ground plane shadows; drop an .hdr onto the window; persist the HDRI choice

Baking & meshes
- [ ] High → low poly baking: normal, AO, curvature, ID (BVH in a storage buffer, ray cast in
      a fragment shader)
- [ ] Texture sets / multiple materials per mesh, UDIMs
- [ ] ASCII FBX

Engine & quality
- [ ] Profile 4096² painting; avoid full-screen apply/composite per dab batch (dirty rects)
- [ ] Prebuilt release binaries (Linux/macOS/Windows) and a CHANGELOG

Constraint for all of the above: render passes only, `Features::empty()`, default limits (see CLAUDE.md).
