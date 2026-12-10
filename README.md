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
| Mesh I/O | tobj, gltf | OBJ, glTF, GLB |

There's no compute shader dependency: everything is render passes, so it runs on any
wgpu backend (it is tested on a software Vulkan driver in CI-like conditions).

## Build & run

```bash
cargo run --release            # editor
cargo run --release --bin texforge-headless out/   # scripted demo: paints, renders, exports to out/
cargo test --release           # mesh loading + GPU painting tests
```

On macOS no extra dependencies are needed (Metal). On Linux you need Vulkan drivers.

## Features

- **Projection painting.** The brush works in screen space, and each texel projects its
  3D position through the camera. Strokes wrap across UV seams and hard edges with no visible
  seams. A depth test against the viewport stops paint from reaching hidden surfaces, and
  angle fade softens paint on surfaces that face away from the camera.
- **Channels:** base color, roughness, metallic, and height. Each brush channel can be turned
  on or off, so you can, for example, paint roughness only or carve height only.
- **Brush:** size, hardness, flow (builds up within a stroke), opacity (cap per stroke),
  spacing, angle fade; paint/erase; material presets.
- **Brush alphas:** built-in stamps (Square, Spatter, Grunge, Scratches) or any image, with
  rotation, follow-stroke, angle/size jitter and scatter.
- **Symmetry** across the object's X, Y and Z planes, **lazy mouse**, Shift+click straight
  lines, and an **eyedropper** that copies the material under the cursor into the brush.
- **Layers:** paint, fill and adjustment layers. Every layer has a paintable mask, plus
  visibility (Alt+click to solo), opacity, color blend modes (Normal/Multiply/Screen/Overlay/Add)
  and additive height. Drag to reorder, double-click to rename. Images can be imported as a
  paint layer in any channel.
- **Adjustment layers:** hue, saturation, brightness, contrast, roughness and metallic
  offsets applied to everything below, shaped by the layer's mask and generator.
- **Mask generators** (fill and adjustment layers): Edges (wear), Cavity (dirt), Top (dust),
  Noise, Gradient (height), each with level, contrast, noise breakup and invert. These use
  baked per-texel position, normal and curvature.
- **Undo/redo** for strokes, mask operations and every layer change: adding, deleting,
  duplicating, reordering and editing properties. Pixel undo swaps GPU snapshots, so nothing
  is read back to the CPU, and a deleted layer keeps its textures until its undo step expires.
  History is capped by GPU memory (1.5 GB by default, Edit menu) and survives resolution
  changes.
- **UV dilation:** islands are padded by 12 px, so mipmaps and bilinear filtering don't bleed
  across seams.
- **Viewport:** PBR shading with image-based lighting from an analytic studio environment,
  normals derived from height, ACES tone mapping, trilinear/anisotropic mipmapped sampling,
  a wireframe overlay, and views for base color, roughness, metallic, height, normal,
  curvature and a UV checker.
- **Export:** BaseColor (sRGB), Roughness, Metallic, packed ORM, Unity Metallic+Smoothness,
  Height (16-bit in PNG), and a Normal map in OpenGL or DirectX convention. Presets for
  Unreal, Unity, Godot and glTF; PNG or TGA; any output size.
- **Projects:** a `.tfproj` folder holding JSON, the mesh, and one PNG per layer texture
  (16-bit height). Unsaved changes are guarded on close/new/open, autosaved every three
  minutes for crash recovery, and recent projects are one click away. Drop a mesh or a
  `.tfproj` folder on the window to open it.
- **Resolution:** 512 to 4096. Changing it resamples every layer.

### Controls

| Input | Action |
|---|---|
| Left drag | Paint |
| Right drag / Alt + left drag | Orbit |
| Middle drag | Pan |
| Scroll | Zoom |
| `[` `]` | Brush size |
| Shift + click | Straight line from the end of the last stroke |
| `B` / `E` | Paint / Erase |
| `I` | Pick material from the model |
| `M` | Toggle content / mask |
| `F` | Frame mesh |
| `W` | Toggle wireframe |
| `1` / `3` / `7` | Front / right / top view (Ctrl: opposite side) |
| Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z | Undo / Redo |
| Ctrl/Cmd+S, Ctrl/Cmd+E | Save project / Export textures |

## Architecture

```
src/
  engine.rs      GPU core: bake, dab stamping, stroke apply, composite, dilate, viewport, readback
  document.rs    Layer stack, brush, materials (pure data, serde)
  mesh.rs        OBJ/glTF loading, procedural meshes, tangents, curvature
  camera.rs      Orbit camera, picking rays, axis views
  alpha.rs       Brush alphas (built-in stamps, image loading, mips)
  export.rs      Texture-set export and engine presets
  project.rs     Save/load .tfproj, map import
  app.rs         egui editor
  shaders/       bake · dab · apply · composite · dilate · mip · viewport · blit (WGSL)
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

- Texture sets / multiple materials per mesh, UDIMs
- High→low poly baking (AO, curvature, thickness, ID) instead of per-vertex curvature
- Stencils, tablet pressure
- Image-based fills (triplanar), smart materials, HDRI environments
- Layer folders, anchors, blur/sharpen filters
- Viewport shadows

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
