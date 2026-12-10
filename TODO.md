# TexForge TODO

Last updated 2026-12-11 (fourth batch).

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

2026-12-11, second batch (7 feature branches, 159 tests):
- [x] High → low poly normal baking (CPU BVH ray casts, background job, viewport, export,
      project)
- [x] Color ID map (mesh parts / UV islands / file materials / image) + Color selection
      generator with pick-from-model, "Color ID" view
- [x] Smudge and Blur brushes (3D and 2D, content and masks)
- [x] Nested folders, Levels adjustment
- [x] Ground plane shadow catcher + grid, .hdr/.exr drop, persisted display settings,
      viewport screenshots, turntable
- [x] ASCII FBX, FBX pivots / offsets / geometric transform / axis settings
- [x] Release workflow (Linux, Windows, macOS arm64 + x86_64), CHANGELOG, headless demo
      covers the newer features

2026-12-11, third and fourth batches (16 feature branches, 283 tests):
- [x] Clone and stencils in the 2D view; textured brush materials (pick up a fill, paint
      with a smart material)
- [x] Gradient map, color balance, invert, posterize/threshold adjustments; noise, warp and
      directional blur filters
- [x] Mask generator stacks and Anchor generator
- [x] High-poly AO, curvature and ID bakes; mesh map export
- [x] Preferences window, customizable shortcuts (exact modifiers), New project dialog
- [x] `texforge-bench`; parallel project PNG IO
- [x] 22 color blend modes; per-channel blend for roughness, metallic, height
- [x] Symmetry center, radial symmetry, UV mirror and wrap painting
- [x] Camera bookmarks, turntable and beauty renders, reference images
- [x] UV tools: texel density view, seams on the model, island highlight, UV stats
- [x] Layer copy/paste, mask operations, rasterize fill, move commands; grouped undo steps
- [x] Robustness: log file, GPU error/device-loss handling, crash markers, atomic saves,
      GPU memory warning, input validation
- [x] Emissive and opacity: GPU core (painting, composite, viewport); save/export/UI pending
- [x] User guide (`docs/USER_GUIDE.md`) and UI review notes (`docs/guide-review-notes.md`)
- [x] Fix: adjustment generators were applied twice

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
- [ ] Second batch: High poly section of the bake window (load, bake, cancel, reopen project);
      Color ID section + generator Pick toggle (click adds a swatch, doesn't paint); U / J
      smudge and blur feel with a mouse and a pen (smudge uses one motion per batch); nested
      folder drag and drop and indentation; Levels sliders; ground + grid look, turntable,
      Save viewport image…, HDRI drop, settings restored after restart; an ASCII FBX from
      Maya/3ds Max.
- [ ] Third/fourth batches: textured brush ("Paint with", pick up); symmetry & tiling section
      and "Set from cursor"; blend combo groups and the Channels row; Cameras section,
      turntable/beauty windows, Reference window; UV info section and island hover; layer
      context menu (copy/paste, Mask submenu, rasterize, move); Preferences and shortcut
      editor; New project dialog; device-lost modal and memory warning; Emissive/Opacity views
      and opacity modes.
- [ ] Release workflow has never run: try a `workflow_dispatch` run before the first tag.
- [ ] `cargo fmt`: the code doesn't match rustfmt at any width. One big formatting commit
      (with a `rustfmt.toml`, e.g. `max_width = 130`) then `fmt --check` in CI?
- [ ] Push and watch CI (new deps: `fbxcel`, `exr`; macOS/Windows builds).

## Known limits of what was built

- Non-Normal folder blend modes are approximate for multi-layer groups. Locking a folder
  doesn't lock its members. Folders deeper than 8 levels composite flat.
- Merge down needs a paint layer below.
- Emissive is stored as 8-bit 0–1 (no HDR intensity). Folder emissive mixes by the folder
  mask without a blend mode. Blended opacity in the viewport writes depth, so transparent
  surfaces hide what's behind them.
- The memory warning is an estimate (wgpu reports no VRAM size) and only guards resolution
  changes. Two editors running at once make the second one think the first crashed.
- Turntable renders write PNG frames, not GIF/video.
- Thickness bake is approximate for meshes with holes; the Light generator casts no shadows.
- FBX: 7.x only (FBX 6 ASCII is refused); only the XYZ rotation order is tested. "Reload mesh" re-reads the project's own copy
  once saved.
- Smart materials exclude paint layers and hand-painted masks.
- Fill layers have no normal-map channel (normals come from height plus the baked high-poly
  normal). The high-poly bake makes normals only; GPU copy is 8-bit.
- Smudge carries no paint between batches beyond the strength mix; blur weights roughness,
  metallic and height by the color alpha.
- The Color selection generator ignores level/contrast/noise.

## Next

Painting
- [ ] Emissive and opacity: project save/load, export channels, brush/fill UI, image sources

Layers
- [ ] Normal-map channel in the composite (image fills, painting)

Baking & meshes
- [ ] Texture sets / multiple materials per mesh, UDIMs

Engine & quality
- [ ] 4096² painting: reuse the composite below the painted layer during a stroke, then
      dirty rects (`texforge-bench` measures it: about 2.5 ms per layer per composite)

Constraint for all of the above: render passes only, `Features::empty()`, default limits (see CLAUDE.md).
