# TexForge

An open-source, GPU-driven 3D texture painter in the spirit of Substance Painter.
Paint PBR materials directly onto a mesh, stack paint and fill layers with masks and
procedural generators, and export game-ready texture sets.

![editor](docs/editor.png)

## Stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** | Native speed, no GC hitches mid-stroke, safe GPU resource lifetimes |
| GPU | **wgpu** (WGSL) | Metal on macOS, Vulkan/DX12 elsewhere, WebGPU later from the same code |
| UI | **egui / eframe** | Immediate-mode, shares the wgpu device so the viewport is a zero-copy texture |
| Math | glam | |
| Mesh I/O | tobj, gltf, fbxcel | OBJ, glTF, GLB, FBX (binary and ASCII) |

There's no compute shader dependency: everything is render passes, so it runs on any
wgpu backend (it is tested on a software Vulkan driver in CI-like conditions).

## Build & run

```bash
cargo run --release            # editor
cargo run --release --bin texforge-headless out/   # scripted demo: paints, renders, exports to out/
cargo run --release --bin texforge-export -- my.tfproj out/ --template Unreal   # export from a build pipeline
cargo test --release           # mesh loading + GPU painting tests
```

On macOS no extra dependencies are needed (Metal). On Linux you need Vulkan drivers.

## Features

### Painting

- **Projection painting.** The brush works in screen space, and each texel projects its
  3D position through the camera. Strokes wrap across UV seams and hard edges with no visible
  seams. A depth test against the viewport stops paint from reaching hidden surfaces, and
  angle fade softens paint on surfaces that face away from the camera. It works with
  perspective and orthographic cameras.
- **2D texture view.** Paint directly in UV space next to (or instead of) the 3D view, with
  pan/zoom, channel modes and a UV wireframe. Strokes show up in both views at once.
- **Channels:** base color, roughness, metallic, height, emissive and opacity. Each brush
  channel can be turned on or off, so you can, for example, paint roughness only or carve
  height only. Opacity shows as a cutout or blended in the viewport (see-through, with
  the back faces and what's behind visible; painting still hits the front surface).
- **Brush:** size, hardness, flow (builds up within a stroke), opacity (cap per stroke),
  spacing, angle fade, flow and size jitter; paint/erase; material presets.
- **Brush presets:** eight built-ins (hard round, soft airbrush, grunge dirt, scratches,
  spatter, chalk, height bump, eraser) plus your own, saved with their alpha.
- **Pen pressure** to size and/or flow, with a minimum and a curve.
- **Brush alphas:** built-in stamps (Square, Spatter, Grunge, Scratches) or any image, with
  rotation, follow-stroke, angle/size jitter and scatter.
- **Stencils:** a screen-space image that masks the brush; move, scale and rotate it in the
  viewport, tiled or not.
- **Clone tool:** copy a layer's content from a source offset you set with Ctrl+click, in
  the 3D and the 2D view (stencils work in both views too).
- **Textured brushes:** paint with a material whose channels come from images or procedural
  patterns: pick up a fill layer as the brush material, or paint with a smart material.
- **Smudge and Blur brushes:** drag paint along the stroke or soften it, in the 3D and 2D
  views, on content or masks.
- **Polygon fill:** fill a triangle, a connected mesh part, a UV island or the whole mesh
  with the brush material (or clear it), on content or masks. Drag a rectangle to fill many
  faces, or draw a lasso or polygon lasso (also in the 2D view); the faces under the cursor
  are highlighted first.
- **Symmetry** across the object's X, Y and Z planes through a movable center (or "set from
  cursor"), **radial symmetry** with up to 32 copies around an axis, and in the 2D view
  mirroring across U/V plus **wrap-around painting** for tileable textures. Guides show the
  mirror planes in both views.
- **Path tool** (`P`): place points on the model or in the 2D view, adjust them, and paint a
  smooth curve along them as one stroke, open or closed, with taper. Good for seams and
  stitches.
- **Decals** (`K`): place an image over the 3D view, move, scale and rotate it, and project
  it onto the model in one step (visible surfaces only), with color, roughness, metallic,
  height (from the brush or the image's brightness) and emissive as separate options. The
  lasso fill can also paint pixel-accurately, with a smooth edge, instead of by faces.
- **Geometry mask:** limit painting to selected mesh parts, UV islands or materials, and hide
  or isolate parts (Alt+I, Alt+H) to reach the ones behind.
- **Colors:** recent colors, palettes with GIMP `.gpl` import/export, a built-in PBR
  reference palette, hex and HSV input, and a hint when a base color is outside the usual
  PBR range.
- **Lazy mouse**, Shift+click straight lines, and an **eyedropper** that copies the material
  under the cursor into the brush.

### Layers and materials

- **Layers:** paint, fill, adjustment and filter layers, and folders. Every layer has a
  paintable mask, plus visibility (Alt+click to solo), opacity, 22 color blend modes
  (Normal, Multiply, Screen, Overlay, Add, Darken, Lighten, dodges and burns, Soft/Hard/Vivid/
  Linear Light, Difference, Exclusion, Subtract, Divide, Hue, Saturation, Color, Luminosity)
  and separate blend modes for roughness, metallic and height. Drag to reorder (also into and
  out of folders), double-click to rename, lock (locking a folder locks its contents),
  thumbnails. Images can be imported as a
  paint layer in any channel.
- **Layer operations:** copy and paste layers and folders (also between projects, at any
  resolution), move to top/bottom or into a new folder, rasterize a fill into a paint layer,
  export a layer's content, and mask operations: invert, clear, mask from alpha or from the
  color ID selection, bake the generators into a paintable mask, import and export masks.
- **Folders** blend their contents as one, with their own blend mode, opacity, mask and
  generator. Folders nest.
- **Merge down and flatten**, both undoable; merging onto a fill layer rasterizes it first.
- **Adjustment layers:** hue, saturation, brightness, contrast, roughness and metallic
  offsets, Levels (input/output range and gamma on color, roughness, metallic or height),
  gradient map, color balance, invert, posterize and threshold, applied to everything below,
  shaped by the layer's mask and generator.
- **Filter layers:** blur, sharpen, noise, warp and directional blur of everything below,
  shaped by a mask and generator.
- **Fill layers** take each channel from a constant, an image or a procedural pattern
  (noise, cells, fractal noise, scratches, grunge, bricks, tiles, stripes, dots, cell edges,
  wood grain, leaks and checker). Images project through the UVs (tiling, offset, rotation),
  triplanar, planar, spherical or cylindrical, with a 3D center, rotation and stretch and
  "Fit to mesh".
- **Normal-map channel:** paint normals with a textured brush or a constant tilt, take a
  fill's normal from an image (OpenGL or DirectX), and blend each layer's normal as Normal
  or Combine (whiteout). Layer normals show in the viewport and are combined into the
  exported normal map.
- **Import texture sets:** File > Import texture set reads a folder of PBR maps (base color,
  roughness/gloss, metallic, height, normal, emissive, opacity, packed ORM/MRA) and makes a
  fill layer from them.
- **Material browser** with rendered sphere thumbnails of presets, built-ins and your library.
- **Smart materials:** save layers (with their generators and images) as a `.tfmat` in your
  library and apply them to any project in one undoable step. Paint layers and painted masks
  are saved as pixels (they line up on the same UV layout). Twelve built-ins: painted metal,
  rusty iron, worn plastic, dusty surface, gold, rubber, old bricks, cracked concrete, wood
  planks, scratched steel, leaking rust, ceramic tiles.
- **Mask generators** (fill, adjustment, filter layers and folders): Edges (wear), Cavity
  (dirt), Top (dust), Noise, Gradient (height), AO dirt, Thickness, World-space gradient,
  Edge wear with a width in world units, a directional Light, Color selection (pick colors
  from the ID map, with tolerance and softness), **Height blend** (show a layer where its
  height rises above the stack below: dirt in joints, moss in cracks), **Pattern** (any procedural pattern, in UV
  or triplanar, as a mask) and **Anchor** (reuse the painted alpha, height or luminance of
  another layer). Each has level, contrast, noise breakup and
  invert, and a layer can stack up to three more generators (multiply, add, subtract, max,
  min, replace).
- **Smart masks:** save a layer's generator setup as a `.tfmask` and apply it anywhere; eight
  built-ins (edge wear, chipped edges, cavity dirt, dust, leaks, ground dirt, scratched
  edges, sun-bleached).
- **Mask effects:** blur, levels, grow/shrink, sharpen and a gradient fill for painted masks,
  with a live preview, each one undo step; blur and grow stay inside UV islands.
- **Mesh map baking:** ambient occlusion and thickness, baked on the GPU in the background
  and saved with the project. Baked AO also shades the viewport and can be exported.
- **High → low poly normal baking:** load a high-poly mesh and bake its detail into a
  tangent-space normal map on the paint mesh (front/rear ray distances, background job with
  progress). The baked normal shades the viewport, combines with painted height in the
  exported normal map, and is saved with the project. The same bake also produces
  high-poly AO, curvature and an ID map; all mesh maps can be exported as 16-bit PNGs.
- **Color ID map** from mesh parts, UV islands, the file's materials, vertex colors, or an ID
  texture you load, shown in the "Color ID" view and used by the Color selection generator.
- **Undo/redo** for strokes, fills, mask operations and every layer change: adding, deleting,
  duplicating, reordering, merging and editing properties. Pixel undo swaps GPU snapshots, so
  nothing is read back to the CPU, and a deleted layer keeps its textures until its undo step
  expires. History is capped by GPU memory (1.5 GB by default, Preferences > Painting) and survives
  resolution changes. The History window (Ctrl+H) lists every step by name and jumps to
  any of them.

### Viewport

- PBR shading with image-based lighting from built-in environments (studio, outdoor sky,
  neutral) or your own `.hdr`/`.exr`, with rotation, exposure and intensity.
- Environment background with blur, directional shadows, SSAO, and ACES, Filmic or linear
  tone mapping.
- Orthographic or perspective camera, field of view, frame the mesh or orbit around the
  point under the cursor.
- Optional ground plane that catches the mesh's shadow, with a grid; environment turntable.
- Drop an `.hdr`/`.exr` onto the window to light with it; display settings are remembered
  between sessions.
- Save a viewport screenshot at the window size, 2× or 4K (View menu).
- Post effects: bloom on emissive surfaces, vignette and color grading (contrast,
  saturation, temperature, tint), plus an emissive intensity for the viewport.
- Trilinear/anisotropic mipmapped sampling, normals derived from height, a wireframe
  overlay, and views for base color, roughness, metallic, height, normal, curvature, a UV
  checker, color ID and texel density.
- **UV inspection:** UV seams drawn on the model, the island under the cursor highlighted in
  3D and 2D, and UV statistics (islands, coverage, overlap, faces outside 0–1, flipped faces).
- **Camera bookmarks** saved with the project, **turntable renders** (PNG frames or an animated GIF), **beauty
  shots** up to 8K with an optional transparent background, and a floating **reference
  image** window.

### Files and export

- **Export templates:** pack any channel (base color, roughness, metallic, height, normal,
  baked AO, constants, each optionally inverted) into any output file, with `$project`,
  `$mesh` and `$map` name patterns. Built-in templates for Unreal, Unity, Godot and glTF, and
  your own saved as JSON. Emissive and opacity maps are added when the project uses them.
- **glTF / GLB model export** (File menu or `texforge-export --gltf`): the mesh in its
  original scale (or normalized) with base color, ORM, normal and emissive textures
  embedded, opacity in the base color alpha (OPAQUE, MASK or BLEND picked from the painted
  opacity) and the emissive intensity, ready for any glTF viewer or engine.
- **Emissive intensity** (0–16) for exports: EXR keeps the HDR values, glTF writes it as
  `KHR_materials_emissive_strength`. Templates can put opacity into the base color alpha.
- PNG (8/16-bit), TGA and EXR (half/float), any output size, configurable UV padding
  (including infinite), Normal map in OpenGL or DirectX convention. Export settings are saved
  with the project.
- **Projects:** a `.tfproj` folder holding JSON, the mesh, one PNG per layer texture (16-bit
  height), the images used by fills, and the baked maps. Unsaved changes are guarded on
  close/new/open, autosaved every three minutes for crash recovery, and recent projects are
  one click away. Drop a mesh or a `.tfproj` folder on the window to open it. Saves are
  atomic: a failed or interrupted save never damages the previous one.
- **Preferences:** UI scale, theme, autosave interval, default export preset and resolution,
  pen pressure defaults, undo memory, and **customizable keyboard shortcuts**. File > New
  project asks for the mesh, texture size, normal convention, preset and baking.
- **Robustness:** a rotating log file (Help > Open log folder), "Copy system info" for bug
  reports, GPU errors in the status bar, a clear message when the GPU device is lost, a
  warning before resolution changes that would exceed GPU memory, and validation of
  projects, meshes and images on load.
- **Meshes:** OBJ, glTF/GLB and FBX 7 (binary or ASCII, with pivots and geometric offsets),
  with vertex colors; reload the mesh from disk while keeping layers. Meshes without UVs are
  unwrapped automatically, and File > Auto unwrap UVs… makes new UVs for any mesh.
- **Resolution:** 512 to 4096. Changing it resamples every layer.
- **UV dilation:** islands are padded in the viewport so mipmaps and bilinear filtering
  don't bleed across seams.

### Controls

Every key can be changed in Edit > Preferences > Shortcuts. Shortcuts match modifiers
exactly, so `B` doesn't fire while Ctrl is held.

| Input | Action |
|---|---|
| Left drag | Paint |
| Right drag / Alt + left drag | Orbit |
| Middle drag | Pan |
| Scroll | Zoom |
| `[` `]` | Brush size |
| Shift + click | Straight line from the end of the last stroke |
| `B` / `E` / `C` | Paint / Erase / Clone |
| `U` / `J` | Smudge / Blur |
| Ctrl + click (Clone) | Set the clone source |
| `G` | Polygon fill (click to fill, drag a rectangle for many faces) |
| `S` + left / right drag | Move / scale and rotate the stencil |
| `I` | Pick material from the model |
| `M` | Toggle content / mask |
| `F` / `Home` | Frame mesh (in the 2D view, `Home` fits the texture) |
| Shift + `F` | Orbit around the point under the cursor |
| `5` | Orthographic / perspective |
| `F2` / `F3` / `F4` | 3D / 2D / split view |
| Space + drag (2D view) | Pan |
| `W` | Toggle wireframe |
| `1` / `3` / `7` | Front / right / top view (Ctrl: opposite side) |
| Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z | Undo / Redo |
| Ctrl/Cmd+C, Ctrl/Cmd+V | Copy / paste the selected layer |
| Ctrl+Alt+N / F / D, Delete | New paint layer / new fill layer / duplicate / delete layer |
| Ctrl+Alt+M, Ctrl+Alt+E | Merge down / flatten |
| Ctrl+Shift+S | Save project as |
| Ctrl+Alt+1 … 9 | Go to camera bookmark 1 … 9 |
| Ctrl/Cmd+S, Ctrl/Cmd+E | Save project / Export textures |

## Architecture

```
src/
  engine.rs      GPU core: bake, dab stamping, stroke apply, composite, dilate, viewport, readback
  engine/        Engine features in child modules: brush (stencil, clone), brushmat (textured
                 brush), symmetry, layerops (copy/paste, mask ops, rasterize), uvtools,
                 memguard (GPU memory estimate), fill (polygon fill),
                 layers (folders, filters, merge, thumbnails), materials (image fills),
                 bake (AO, thickness), hpbake (high-poly normal), idmask (color ID map),
                 smudge (smudge/blur), viewport (IBL, shadows, SSAO, ground), uvview (2D view), io
  document.rs    Layer stack, brush, materials (pure data, serde)
  mesh.rs        OBJ/glTF/FBX loading, procedural meshes, tangents, curvature
  fbx.rs         FBX scene graph and transforms; fbx_ascii.rs: ASCII FBX parser
  hpbake.rs      High → low poly normal baking (CPU ray casts); idmap.rs: color ID maps
  bvh.rs         Ray-cast acceleration; mesh_topology.rs: mesh parts and UV islands
  camera.rs      Orbit camera (perspective/ortho), picking rays, axis views
  alpha.rs       Brush alphas (built-in stamps, image loading, mips)
  presets.rs     Brush presets
  environment.rs HDRI loading and built-in environments; display_prefs.rs: saved display settings
  export.rs      Texture-set export; export_template.rs: channel-packing templates
  smart_material.rs  Smart materials (.tfmat)
  project.rs     Save/load .tfproj (atomic), map import
  shortcuts.rs   Rebindable shortcuts; prefs.rs: preferences; logging.rs, robust.rs: log
                 file, crash markers, input checks
  uv_stats.rs    UV statistics and texel density; mesh_maps.rs: mesh map export;
                 turntable.rs: turntable renders
  app.rs, app/   egui editor
  shaders/       WGSL, one file per pass family
```

**One stroke, per frame:**

1. `dab`: the mesh is rasterized in UV space, instanced once per dab. Each texel projects
   to the screen, gets tested against the brush circle and the viewport depth buffer, and
   accumulates into an R16F stroke mask with "over" blending. This is where flow builds up.
2. `apply`: the layer as it was before the stroke is combined with the stroke mask times
   opacity and written back into the layer. Opacity therefore caps the stroke, just as in
   Substance Painter. The before-stroke snapshot also serves as the undo entry.
3. `composite`: layers are blended bottom to top with ping-pong targets. Fill layers evaluate
   their generators from the baked maps.
4. `dilate`: each texel is replaced by its nearest covered texel, using a lookup that is
   precomputed for each mesh and resolution.
5. `mip`: the material's mip chain is rebuilt with 2×2 box-filter passes, for the viewport's
   trilinear sampling.

**Layer storage at 2048²:** about 92 MB per paint layer: RGBA8 color+alpha, RGBA8
roughness/metallic with their alphas, RG16F height+alpha, RGBA8 emissive+coverage, RG8
opacity+coverage, the tangent-space normal with coverage, and an R8 mask. Fill layers store only the mask (4 MB).

## Roadmap (not implemented yet)

- Texture sets / multiple materials per mesh, UDIMs
- Dirty-rect painting for faster strokes on the lower layers of big stacks (painting on top
  already reuses the composite below: 9 ms instead of 98 ms per frame at 4096² with 30
  layers)

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
