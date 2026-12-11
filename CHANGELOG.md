# Changelog

All notable changes to TexForge are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Painting

- Projection painting through perspective and orthographic cameras, with a depth test and
  angle fade. Strokes wrap UV seams.
- 2D UV view: paint in texture space with pan and zoom, channel modes and a UV wireframe.
  Strokes show up in both views.
- Channels for base color, roughness, metallic and height, each switchable per brush.
- Brush controls: size, hardness, flow, opacity, spacing, angle fade, flow and size jitter,
  paint/erase, material presets.
- Brush presets: eight built-ins plus user presets saved with their alpha.
- Pen pressure mapped to size and/or flow, with a minimum and a curve.
- Brush alphas: built-in stamps (Square, Spatter, Grunge, Scratches) or any image, with
  rotation, follow-stroke, angle and size jitter, and scatter.
- Stencils: a screen-space image that masks the brush, movable, scalable and rotatable.
- Clone tool with a source offset set by Ctrl+click, in the 3D and 2D views; stencils also
  work in the 2D view.
- Textured brushes: paint with a material whose channels come from images or procedural
  patterns, picked up from a fill layer or a smart material.
- Polygon fill of a triangle, a connected mesh part, a UV island or the whole mesh, on
  content or masks, with rectangle drag for many faces.
- Smudge (`U`) and Blur (`J`) brushes, in the 3D and 2D views, on content and masks.
- Symmetry across X, Y and Z through a movable center, radial symmetry (up to 32 copies),
  U/V mirroring and wrap-around painting in the 2D view, lazy mouse, Shift+click straight
  lines, and an eyedropper.
- Emissive and opacity channels in painting, fills (constant, image or pattern),
  compositing, the viewport (cutout or blended opacity, Emissive and Opacity views),
  projects and exports.
- Symmetry guides in the 3D and 2D views.
- Lasso and polygon lasso for polygon fill, in the 3D and 2D views.
- Decal tool (`K`): project an image onto the model once, with per-channel options (height
  from the image's brightness, emissive); pixel-accurate lasso painting with a smooth edge.
- Transparent surfaces glow with bloom, cast shadows only where mostly opaque, and are drawn
  back to front.
- Path tool (`P`): paint along a curve through points placed on the model or in the 2D view.
- Geometry mask: paint only on selected mesh parts, UV islands or materials; hide and isolate
  parts (Alt+I / Alt+H).
- Recent colors, palettes (GIMP `.gpl` import/export, a PBR reference palette), hex and HSV
  input, and a PBR range hint for base colors.
- Normal-map channel: paint normals with a textured brush or a constant tilt, image normal
  maps in fills (OpenGL or DirectX), Normal or Combine (whiteout) blending per layer, shown
  in the viewport and combined into the exported normal map.

### Layers & materials

- Paint, fill, adjustment and filter layers, plus folders. Every layer has a mask, visibility
  (Alt+click to solo), opacity, 22 color blend modes (including Soft Light, Difference, Hue,
  Saturation, Color and Luminosity) and separate blend modes for roughness, metallic and
  height.
- Drag to reorder (also into and out of folders), double-click to rename, lock layers, and
  show layer thumbnails.
- Folders blend their contents as one, with their own blend mode, opacity, mask and generator,
  and nest inside each other.
- Merge down and flatten, both undoable. Merging onto a fill layer rasterizes it first.
- Locking a folder locks the layers inside it. Folders nest at most 8 levels.
- Copy and paste layers and folders (also between projects and resolutions), move to
  top/bottom or into a new folder, rasterize a fill, export a layer, and mask operations
  (invert, clear, from alpha, from the color ID selection, bake generators into the mask,
  import, export).
- Adjustment layers: hue, saturation, brightness, contrast, roughness and metallic offsets, and
  Levels on color, roughness, metallic or height, gradient map, color balance, invert,
  posterize and threshold.
- Filter layers: blur, sharpen, noise, warp and directional blur.
- Fill layers take each channel from a constant, an image (UV, triplanar, planar, spherical
  or cylindrical projection, with a 3D transform and "Fit to mesh") or a procedural pattern
  (noise, cells, fractal noise).
- Material browser with rendered sphere thumbnails.
- Brush variation: hue, saturation, value, roughness and metallic change randomly from
  stroke to stroke, or from stamp to stamp; the brush panel shows a stroke preview.
- Height blend mask generator and the "Dirt in the joints" smart material.
- Mask effects have a live preview and stay inside UV islands.
- Blended opacity in the viewport is see-through: back faces and what's behind show, and
  painting still hits the front surface.
- Pattern mask generator: any procedural pattern as a mask (UV or triplanar); the leaking
  rust, brick and tile smart materials use it.
- Smart masks (`.tfmask`) with eight built-ins, and mask effects: blur, levels, grow/shrink,
  sharpen, gradient.
- Ten more procedural patterns (scratches, grunge, bricks, tiles, stripes, dots, cell edges,
  wood grain, leaks, checker) and six more built-in smart materials. Smart materials can
  hold paint layers and painted masks.
- Import texture set: a folder of PBR maps (including packed ORM/MRA, gloss and DirectX
  normals) becomes a fill layer in one undoable step.
- Smart materials: save fill and adjustment layers as a `.tfmat` in a library and apply them
  in one undoable step. Six built-ins: painted metal, rusty iron, worn plastic, dusty
  surface, gold, rubber.
- Mask generators: Edges, Cavity, Top, Noise, Gradient, AO dirt, Thickness, world-space
  gradient, edge wear with a width in world units, a directional Light, Color selection
  from the ID map, and Anchor (reuse another layer's painted alpha, height or luminance).
  Up to three more generators can be stacked on a mask.
- Undo and redo for strokes, fills, mask operations and every layer change. History is capped
  by GPU memory (1.5 GB by default) and survives resolution changes.
- History window (Ctrl+H): every undo step by name; click one to go back or forward to it.

### Baking

- Ambient occlusion and thickness bakes, computed on the GPU in the background, saved with
  the project, and used by the AO dirt and thickness generators.
- Baked AO shades the viewport and is included in exports.
- High → low poly normal baking from a loaded high-poly mesh, shown in the viewport, blended
  into the exported normal map and saved with the project. It also bakes high-poly AO,
  curvature and an ID map, and all mesh maps can be exported as 16-bit PNGs.
- Color ID map from mesh parts, UV islands, file materials, vertex colors or a loaded ID
  texture, with a "Color ID" view.
- Object-space normal, position and vertex color maps in the mesh map export.

### Viewport

- PBR shading with image-based lighting from built-in environments (studio, outdoor sky,
  neutral) or your own `.hdr`/`.exr`, with rotation, exposure and intensity.
- Environment background with blur, directional shadows, SSAO, and ACES, Filmic or linear
  tone mapping.
- Orthographic or perspective camera, adjustable field of view, frame the mesh, and orbit
  around the point under the cursor.
- Trilinear and anisotropic mipmapped sampling, normals derived from height, a wireframe
  overlay, and views for base color, roughness, metallic, height, normal, curvature and a UV
  checker.
- Ground plane with the mesh's shadow and an optional grid; environment turntable.
- Drop an `.hdr`/`.exr` onto the window; display settings persist across sessions.
- Viewport screenshots at window size, 2× or 4K; beauty shots up to 8K with an optional
  transparent background; turntable renders as PNG frames.
- Camera bookmarks saved with the project, and a floating reference image window.
- Post effects: bloom from emissive surfaces, vignette and color grading; viewport emissive
  intensity. Bloom keeps transparent beauty shots usable (the glow raises alpha).
- UV inspection: texel density view, UV seams on the model, island highlight, UV statistics.

### Files & export

- Export templates: pack any channel (base color, roughness, metallic, height, normal, baked
  AO, constants, each optionally inverted) into any output file, with `$project`, `$mesh` and
  `$map` name patterns. Built-in templates for Unreal, Unity, Godot and glTF, plus user
  templates saved as JSON.
- PNG (8 and 16 bit), TGA and EXR (half and float), any output size, configurable UV padding,
  and normal maps in OpenGL or DirectX convention. Export settings are saved with the project.
- Projects are `.tfproj` folders with JSON, the mesh, one PNG per layer (16-bit height), the
  images used by fills, and the baked maps. Autosave every three minutes, a recovery offer
  after a crash, an unsaved-changes guard, and a recent-projects list.
- Meshes load from OBJ, glTF/GLB and FBX 7 (binary or ASCII, with pivots, geometric offsets
  and axis settings). The mesh can be reloaded from disk while
  keeping the layers.
- Resolution from 512 to 4096. Changing it resamples every layer and warns first if the
  estimated GPU memory gets too high.
- glTF / GLB model export with embedded textures (File menu, `texforge-export --gltf`).
- Emissive and Opacity export files, added when the project uses them.
- glTF: opacity in the base color alpha with OPAQUE/MASK/BLEND chosen from the painted
  opacity, emissive strength, and an original-scale switch. Export emissive intensity (HDR in
  EXR) and an "Opacity in base color alpha" option for templates.
- Painting on the top layer of a big stack reuses the composite below it: a stroke frame at
  4096² with 30 layers takes 9 ms instead of 98 ms.
- Shortcuts for new/duplicate/delete layer, merge down, flatten, Save as, and camera
  bookmarks 1–9.
- Atomic project saves; parallel PNG encoding and decoding makes save and load 2–3× faster.
- Preferences window (UI scale, theme, autosave, defaults, undo memory) with customizable
  keyboard shortcuts that match modifiers exactly, and a New project dialog.
- Log file with rotation, "Copy system info", GPU error and device-loss handling, crash
  markers, and validation of projects, meshes and images on load.
- Copy/paste layer shortcuts (Ctrl+C / Ctrl+V).
- Drop a mesh or a `.tfproj` folder onto the window to open it.
- Meshes without UVs are unwrapped automatically; File > Auto unwrap UVs… generates new UVs
  for any mesh. Vertex colors load from OBJ, glTF and FBX, with a Vertex color view.
- Turntables as animated GIFs.
- Better automatic UV packing (skyline with rotation: about 35% more coverage on curved
  meshes); a 200k-triangle mesh unwraps in a quarter of a second.
- Composite submits faster with many layers (per-layer generator buffers are reused).

### Fixed

- Adjustment layers with a generator applied it twice, so their effect came out squared.
- The Color selection generator now honors level, contrast, noise and invert.
- GPU tests could segfault when they created devices in parallel (NVIDIA driver).
- Two editors running at once no longer make the second one offer crash recovery, and the
  second one doesn't autosave over the first's recovery file.
- OBJ material files are copied into the project, so file materials survive a save.
- The wireframe no longer draws hidden parts; smart material paint is resampled smoothly.
- The automatic unwrap splits charts that would fold over themselves (spirals, bumpy
  surfaces) and merges tiny charts.
- Planar fill projections ignored the 2D rotation; spherical projections shimmer less at the
  poles.

### Tooling

- `texforge-export` command-line tool: exports a project's textures from a build pipeline.
- `texforge-bench` benchmark for strokes, compositing, undo, resolution changes and project
  IO.
- User guide in `docs/USER_GUIDE.md`.
- `texforge-headless` scripted demo, run in CI, that paints, renders, saves and loads a
  project, exports, and exercises the newer features.
- CI: clippy with warnings as errors, and the test suite on a software Vulkan driver. It fails
  if the GPU tests are skipped.
- Release workflow: prebuilt archives for Linux x86_64, Windows x86_64, and macOS arm64 and
  x86_64, with SHA256 checksums. Tag pushes publish a GitHub release.
