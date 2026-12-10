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
- **Channels:** base color, roughness, metallic, and height. Each brush channel can be turned
  on or off, so you can, for example, paint roughness only or carve height only.
- **Brush:** size, hardness, flow (builds up within a stroke), opacity (cap per stroke),
  spacing, angle fade, flow and size jitter; paint/erase; material presets.
- **Brush presets:** eight built-ins (hard round, soft airbrush, grunge dirt, scratches,
  spatter, chalk, height bump, eraser) plus your own, saved with their alpha.
- **Pen pressure** to size and/or flow, with a minimum and a curve.
- **Brush alphas:** built-in stamps (Square, Spatter, Grunge, Scratches) or any image, with
  rotation, follow-stroke, angle/size jitter and scatter.
- **Stencils:** a screen-space image that masks the brush; move, scale and rotate it in the
  viewport, tiled or not.
- **Clone tool:** copy a layer's content from a source offset you set with Ctrl+click.
- **Smudge and Blur brushes:** drag paint along the stroke or soften it, in the 3D and 2D
  views, on content or masks.
- **Polygon fill:** fill a triangle, a connected mesh part, a UV island or the whole mesh
  with the brush material (or clear it), on content or masks. Drag a rectangle to fill many
  faces; the faces under the cursor are highlighted first.
- **Symmetry** across the object's X, Y and Z planes, **lazy mouse**, Shift+click straight
  lines, and an **eyedropper** that copies the material under the cursor into the brush.

### Layers and materials

- **Layers:** paint, fill, adjustment and filter layers, and folders. Every layer has a
  paintable mask, plus visibility (Alt+click to solo), opacity, color blend modes
  (Normal/Multiply/Screen/Overlay/Add) and additive height. Drag to reorder (also into and
  out of folders), double-click to rename, lock, thumbnails. Images can be imported as a
  paint layer in any channel.
- **Folders** blend their contents as one, with their own blend mode, opacity, mask and
  generator. Folders nest.
- **Merge down and flatten**, both undoable.
- **Adjustment layers:** hue, saturation, brightness, contrast, roughness and metallic
  offsets, and Levels (input/output range and gamma on color, roughness, metallic or
  height), applied to everything below, shaped by the layer's mask and generator.
- **Filter layers:** blur and sharpen everything below, shaped by a mask and generator.
- **Fill layers** take each channel from a constant, an image (UV projection with tiling,
  offset and rotation, or triplanar) or a procedural pattern (noise, cells, fractal noise).
- **Smart materials:** save fill and adjustment layers (with their generators and images) as
  a `.tfmat` in your library and apply them to any project in one undoable step. Six
  built-ins: painted metal, rusty iron, worn plastic, dusty surface, gold, rubber. Paint
  layers and hand-painted masks are not included.
- **Mask generators** (fill, adjustment, filter layers and folders): Edges (wear), Cavity
  (dirt), Top (dust), Noise, Gradient (height), AO dirt, Thickness, World-space gradient,
  Edge wear with a width in world units, a directional Light, and Color selection (pick
  colors from the ID map, with tolerance and softness). Each has level, contrast,
  noise breakup and invert.
- **Mesh map baking:** ambient occlusion and thickness, baked on the GPU in the background
  and saved with the project. Baked AO also shades the viewport and can be exported.
- **High → low poly normal baking:** load a high-poly mesh and bake its detail into a
  tangent-space normal map on the paint mesh (front/rear ray distances, background job with
  progress). The baked normal shades the viewport, combines with painted height in the
  exported normal map, and is saved with the project.
- **Color ID map** from mesh parts, UV islands, the file's materials, or an ID texture you
  load, shown in the "Color ID" view and used by the Color selection generator.
- **Undo/redo** for strokes, fills, mask operations and every layer change: adding, deleting,
  duplicating, reordering, merging and editing properties. Pixel undo swaps GPU snapshots, so
  nothing is read back to the CPU, and a deleted layer keeps its textures until its undo step
  expires. History is capped by GPU memory (1.5 GB by default, Edit menu) and survives
  resolution changes.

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
- Trilinear/anisotropic mipmapped sampling, normals derived from height, a wireframe
  overlay, and views for base color, roughness, metallic, height, normal, curvature and a UV
  checker.

### Files and export

- **Export templates:** pack any channel (base color, roughness, metallic, height, normal,
  baked AO, constants, each optionally inverted) into any output file, with `$project`,
  `$mesh` and `$map` name patterns. Built-in templates for Unreal, Unity, Godot and glTF, and
  your own saved as JSON.
- PNG (8/16-bit), TGA and EXR (half/float), any output size, configurable UV padding
  (including infinite), Normal map in OpenGL or DirectX convention. Export settings are saved
  with the project.
- **Projects:** a `.tfproj` folder holding JSON, the mesh, one PNG per layer texture (16-bit
  height), the images used by fills, and the baked maps. Unsaved changes are guarded on
  close/new/open, autosaved every three minutes for crash recovery, and recent projects are
  one click away. Drop a mesh or a `.tfproj` folder on the window to open it.
- **Meshes:** OBJ, glTF/GLB and FBX 7 (binary or ASCII, with pivots and geometric offsets);
  reload the mesh from disk while keeping layers.
- **Resolution:** 512 to 4096. Changing it resamples every layer.
- **UV dilation:** islands are padded in the viewport so mipmaps and bilinear filtering
  don't bleed across seams.

### Controls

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
| Ctrl/Cmd+S, Ctrl/Cmd+E | Save project / Export textures |

## Architecture

```
src/
  engine.rs      GPU core: bake, dab stamping, stroke apply, composite, dilate, viewport, readback
  engine/        Engine features in child modules: brush (stencil, clone), fill (polygon fill),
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
  project.rs     Save/load .tfproj, map import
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

**Layer storage at 2048²:** about 52 MB per paint layer: RGBA8 color+alpha, RGBA8
roughness/metallic with their alphas, RG16F height+alpha, and an R8 mask. Fill layers
store only the mask (4 MB).

## Roadmap (not implemented yet)

- Emissive and opacity channels
- Texture sets / multiple materials per mesh, UDIMs
- High-poly AO, curvature and ID bakes (the normal bake exists)
- Anchors; clone and stencils in the 2D view
- Dirty-rect painting for faster 4096² strokes

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
