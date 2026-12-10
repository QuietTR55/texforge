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
- Clone tool with a source offset set by Ctrl+click.
- Polygon fill of a triangle, a connected mesh part, a UV island or the whole mesh, on
  content or masks, with rectangle drag for many faces.
- Smudge (`U`) and Blur (`J`) brushes, in the 3D and 2D views, on content and masks.
- Symmetry across X, Y and Z, lazy mouse, Shift+click straight lines, and an eyedropper.

### Layers & materials

- Paint, fill, adjustment and filter layers, plus folders. Every layer has a mask, visibility
  (Alt+click to solo), opacity, blend modes (Normal, Multiply, Screen, Overlay, Add) and
  additive height.
- Drag to reorder (also into and out of folders), double-click to rename, lock layers, and
  show layer thumbnails.
- Folders blend their contents as one, with their own blend mode, opacity, mask and generator,
  and nest inside each other.
- Merge down and flatten, both undoable.
- Adjustment layers: hue, saturation, brightness, contrast, roughness and metallic offsets, and
  Levels on color, roughness, metallic or height.
- Filter layers: blur and sharpen.
- Fill layers take each channel from a constant, an image (UV projection with tiling, offset
  and rotation, or triplanar) or a procedural pattern (noise, cells, fractal noise).
- Smart materials: save fill and adjustment layers as a `.tfmat` in a library and apply them
  in one undoable step. Six built-ins: painted metal, rusty iron, worn plastic, dusty
  surface, gold, rubber.
- Mask generators: Edges, Cavity, Top, Noise, Gradient, AO dirt, Thickness, world-space
  gradient, edge wear with a width in world units, a directional Light, and Color selection
  from the ID map.
- Undo and redo for strokes, fills, mask operations and every layer change. History is capped
  by GPU memory (1.5 GB by default) and survives resolution changes.

### Baking

- Ambient occlusion and thickness bakes, computed on the GPU in the background, saved with
  the project, and used by the AO dirt and thickness generators.
- Baked AO shades the viewport and is included in exports.
- High → low poly normal baking from a loaded high-poly mesh, shown in the viewport, blended
  into the exported normal map and saved with the project.
- Color ID map from mesh parts, UV islands, file materials or a loaded ID texture, with a
  "Color ID" view.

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
- Viewport screenshots at window size, 2× or 4K.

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
- Resolution from 512 to 4096. Changing it resamples every layer.
- Drop a mesh or a `.tfproj` folder onto the window to open it.

### Tooling

- `texforge-export` command-line tool: exports a project's textures from a build pipeline.
- `texforge-headless` scripted demo, run in CI, that paints, renders, saves and loads a
  project, exports, and exercises the newer features.
- CI: clippy with warnings as errors, and the test suite on a software Vulkan driver. It fails
  if the GPU tests are skipped.
- Release workflow: prebuilt archives for Linux x86_64, Windows x86_64, and macOS arm64 and
  x86_64, with SHA256 checksums. Tag pushes publish a GitHub release.
