# TexForge TODO

Last updated 2026-12-11 (fifth batch).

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
- [x] Emissive and opacity: GPU core (painting, composite, viewport)
- [x] User guide (`docs/USER_GUIDE.md`) and UI review notes (`docs/guide-review-notes.md`)
- [x] Fix: adjustment generators were applied twice

2026-12-11, fifth batch (7 feature branches, 315 tests):
- [x] Emissive and opacity end to end: project files, export files, brush/fill UI, image and
      pattern sources, rasterize
- [x] Composite prefix cache while painting (4096²×30 layers: 98 → 9 ms per top-layer frame)
- [x] UI fixes from the guide review, layer and bookmark shortcuts, symmetry guides
- [x] Planar, spherical and cylindrical fill projections with a 3D transform
- [x] glTF / GLB model export (menu and CLI)
- [x] Material thumbnails
- [x] Color selection levels, merge down onto fills, inherited folder locks, nesting cap
- [x] Fix: parallel GPU device creation segfaulted the NVIDIA driver in tests

2026-12-11, sixth batch (5 feature branches, 345 tests):
- [x] Normal-map channel in layers: painting, image fills (DirectX flip), Normal/Combine
      blending, viewport, export
- [x] History window with named steps (Ctrl+H)
- [x] Post effects: bloom, vignette, color grading
- [x] Import PBR texture sets as fill layers (normal maps included)
- [x] glTF opacity and alpha mode, emissive strength, original-scale switch; emissive
      intensity; planar rotation

2026-12-11, seventh batch (7 feature branches, 399 tests):
- [x] Ten procedural patterns, six smart materials (tuned from renders)
- [x] Geometry mask, hide/isolate parts
- [x] Path tool (3D and 2D)
- [x] Recent colors, palettes (.gpl), hex/HSV input, PBR hint
- [x] Automatic UV unwrap (on load and from the File menu; persists with the project)
- [x] GIF turntables, heartbeat session lock, anchor mismatch warning, paint in smart
      materials
- [x] Vertex colors (OBJ/glTF/FBX), vertex color ID maps and view, object-space mesh maps
- [x] Fix: OBJ material files weren't copied into projects

2026-12-11, eighth batch (6 feature branches, 431 tests):
- [x] Pattern mask generator; leaking rust, bricks and tiles reworked (checked in renders)
- [x] Mask effects (blur, levels, grow/shrink, sharpen, gradient)
- [x] Smart masks (.tfmask, eight built-ins)
- [x] Lasso / polygon lasso fills (3D and 2D, face based)
- [x] Skyline UV packing, wireframe hides hidden parts, bilinear smart material paint
- [x] Reused generator uniform buffers (CPU submit 6.3 → 4.5 ms at 2048²×30); bench
      survives GPU out-of-memory

2026-12-11, ninth batch (5 feature branches, 451 tests):
- [x] Mask effects stay inside UV islands, with a live preview
- [x] Viewport transparency (Blend shows what's behind; painting hits the front surface)
- [x] Auto unwrap never folds a chart over itself; tiny charts merged
- [x] Brush variation per stroke (hue, saturation, value, roughness, metallic) and a stroke
      preview
- [x] Decal tool and pixel-accurate lasso (screen-space projection through the paint camera)

2026-12-11, tenth batch (4 feature branches, 475 tests):
- [x] Per-dab brush variation (recolor pass after apply)
- [x] Height blend mask generator; Dirt in the joints (checked in a render)
- [x] Decal channels, filtered decals, antialiased pixel lasso
- [x] Transparent bloom, shadows skip transparent texels, glass sorted back to front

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
- [ ] Fifth batch: material thumbnails in the browser, emissive/opacity rows in the brush and
      fill editors, projection controls and "Fit to mesh", symmetry guides, the new
      shortcuts, "Export model as glTF…" opened in Blender (check the normal map's
      handedness and that textures aren't flipped).
- [ ] Sixth batch: History window (click steps, Ctrl+H); Viewport post section (bloom on a
      glowing model, vignette, grading); File > Import texture set on a real download
      (Poly Haven / ambientCG, OpenGL and DirectX normals); painting normals with a textured
      brush and the Normal view; glTF with MASK/BLEND opacity in Blender.
- [ ] Seventh batch: Path tool (click/drag/delete points, Enter, taper, 2D view); Geometry
      mask section (picking, tint, hide/isolate with Alt+I/Alt+H); Palettes window and
      .gpl files from GIMP/Krita; Auto unwrap on a real game mesh (chart count, packing);
      GIF turntable size and look; vertex-color meshes from Blender; the new patterns in
      triplanar and the six new smart materials on real models.
- [ ] Tenth batch: Per dab checkbox; Height blend sliders on a real model; decal channel
      toggles and Flip/Fit buttons; Blend opacity with bloom and shadows.
- [ ] Ninth batch: Decal tool feel (drag, Shift/Ctrl+drag, wheel, Enter) and its placement
      vs. the result; pixel-accurate lasso; Blend opacity on a glass-like model; mask effect
      live preview; brush Variation and its preview.
- [ ] Eighth batch: Pattern generator controls; Mask effects window on a painted mask; Smart
      masks section (save, apply, delete); lasso and polygon lasso feel (Enter/double click,
      Esc) in 3D and 2D.
- [ ] Release workflow has never run: try a `workflow_dispatch` run before the first tag.
- [ ] `cargo fmt`: the code doesn't match rustfmt at any width. One big formatting commit
      (with a `rustfmt.toml`, e.g. `max_width = 130`) then `fmt --check` in CI?
- [ ] Push and watch CI (new deps: `fbxcel`, `exr`; macOS/Windows builds).

## Known limits of what was built

- Non-Normal folder blend modes are approximate for multi-layer groups. Moving a folder with
  a deep subtree can still exceed the 8-level nesting cap (it then composites flat).
- Spherical and cylindrical projections show seams; the spherical pole is blurred rather
  than exact.
- glTF MASK/BLEND is decided from covered texels only.
- Emissive is stored as 8-bit 0–1; the HDR intensity is one value for the viewport and one
  for export, not per layer. Folder emissive mixes by the folder
  mask without a blend mode. Blended opacity sorts per draw (back faces, then front faces),
  and per triangle by centroid (re-sorted when the camera moves 2%; not above 300k
  triangles or with hidden parts), so intersecting transparent shells can mis-order.
  Shadows use a 0.5 opacity threshold, not partial shadows.
- Per-dab variation works on content paint strokes only, with hard offsets between stamps
  (the coverage softens them).
- The memory warning is an estimate (wgpu reports no VRAM size) and only guards resolution
  changes. A second editor running at once doesn't autosave.
- Turntable GIFs use a fixed palette per frame (no video formats).
- The auto unwrap packs bounding rectangles (about 52% coverage on a torus, 69% on a
  sphere) with uniform texel density; it doesn't straighten charts.
- Decals don't follow brush symmetry (a mirrored projection would need its own depth view);
  height from luminance is a mix toward 0.5, not a calibrated depth.
- Thickness bake is approximate for meshes with holes; the Light generator casts no shadows.
- FBX: 7.x only (FBX 6 ASCII is refused); only the XYZ rotation order is tested. "Reload mesh" re-reads the project's own copy
  once saved.
- Smart material paint is resampled bilinearly and only lines up on the same UVs.
- The composite shader is at the 16 sampled-texture limit and passes at the 32-byte color
  target limit: a further layer channel needs a different layout. Stacked Anchor masks must
  read the same source (alpha/luminance vs. height) as the primary one. Texture set import
  ignores AO.
- The high-poly bake's GPU copy is 8-bit.
- Smudge carries no paint between batches beyond the strength mix; blur weights roughness,
  metallic and height by the color alpha.

## Next

Baking & meshes
- [ ] Texture sets / multiple materials per mesh, UDIMs

Engine & quality
- [ ] Dirty rects: painting a low layer of a big stack still recomposites everything above
      it (about 2.5 ms per layer at 4096²)

Constraint for all of the above: render passes only, `Features::empty()`, default limits (see CLAUDE.md).
