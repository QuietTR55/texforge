# TexForge User Guide

TexForge is a free, open-source 3D texture painter. You load a mesh, paint on it in 3D
or in its UV layout, stack layers with masks and generators, and export a texture set for
your engine or renderer.

This guide is for artists. It describes what you see in the editor. Where a feature is
still missing or only partly done, the guide says so. Names of buttons, menus and options
are quoted as they appear in the editor.

Contents:

1. [Getting started](#1-getting-started)
2. [Painting](#2-painting)
3. [Layers](#3-layers)
4. [Materials](#4-materials)
5. [Baking](#5-baking)
6. [Viewport](#6-viewport)
7. [Exporting](#7-exporting)
8. [Projects, files and preferences](#8-projects-files-and-preferences)
9. [Keyboard shortcuts](#9-keyboard-shortcuts)
10. [Coming from Substance Painter](#10-coming-from-substance-painter)
11. [Troubleshooting](#11-troubleshooting)

---

## 1. Getting started

### Install and run

TexForge is built from source with Rust:

```bash
cargo run --release
```

This starts the editor. Use `--release`: debug builds are much slower at painting.

- **Linux** needs working Vulkan drivers (see [Troubleshooting](#11-troubleshooting)).
- **macOS** needs nothing extra (it uses Metal).
- **Windows** uses DirectX 12 or Vulkan through wgpu.

Release builds for Linux, Windows and macOS (arm64 and x86_64) are produced by the project's
release workflow. The macOS builds are not signed; see Troubleshooting.

### Your first project

1. Choose **File > New project…** (Ctrl+N).
2. In the **New project** dialog, pick a mesh:
   - **Rounded cube** or **Sphere**, built into the editor, or
   - **Choose file…** to load an OBJ, glTF/GLB or FBX file.
3. Pick a **Texture size**: 512 × 512, 1024 × 1024, 2048 × 2048 or 4096 × 4096.
   The dialog starts at the size set in Preferences (2048 by default).
4. Pick an **Export preset** and a **Normal map** convention (**OpenGL** or **DirectX**).
   This is saved with the project and used by the export window.
5. Keep **Bake mesh maps on create** ticked if you want ambient occlusion and thickness
   for the mask generators (see [Baking](#5-baking)).
6. Click **Create**. Cancel closes the dialog.

The button is disabled until a mesh is chosen when you use **Choose file…**.

To open a mesh without the dialog, drop an OBJ, glTF, GLB or FBX file onto the window. A
`.tfproj` folder dropped onto the window opens that project.

### The interface

The window has four parts.

**Menu bar** (top):

- **File**: **New project…**, **Replace mesh (keep layers)…**, **Reload mesh from disk**
  (only enabled when the mesh came from a file), **Open project…**, **Open recent**,
  **Save project**, **Save project as…**, **Export textures…**.
- **Edit**: **Undo**, **Redo**, **Preferences…**.
- **Texture**: the **Resolution (resamples layers)** radio buttons (512, 1024, 2048,
  4096) and **Bake mesh maps…**.
- **Materials**: toggles the Materials window (see [Materials](#4-materials)).
- **View**: viewport options (see [Viewport](#6-viewport)).
- **Help**: **Controls** opens the list of controls and shortcuts.

On the right of the menu bar: a **View:** drop-down (the view mode: Material, Base color,
Roughness, Metallic, Height, Normal, Curvature, UV islands, Color ID), and a **Layout:**
switch for **3D**, **2D** and **3D | 2D**.

**Brush panel** (left): tool buttons, brush settings, presets, alpha, stencil, and the
channels the brush paints.

**Layers panel** (right): the layer stack, the properties of the selected layer, mask
controls, and the **Display** section.

**Viewport and 2D view** (centre): the 3D view, the UV texture view, or both side by side.

The status line at the bottom shows short messages about the last action.

### Navigating the 3D view

| To | Do |
|---|---|
| Paint | Left-drag on the mesh |
| Orbit | Right-drag, or Alt + left-drag |
| Pan | Middle-drag |
| Zoom | Scroll wheel |
| Frame the mesh | `F` or `Home` |
| Orbit around the point under the cursor | Shift + `F` |
| Switch orthographic / perspective | `5` (or the **Orthographic** option in the **View** menu) |
| Front / right / top view | `1` / `3` / `7` |
| Opposite view (back / left / bottom) | Ctrl + `1` / `3` / `7` |
| Wireframe | `W` |

### Navigating the 2D view

| To | Do |
|---|---|
| Paint | Left-drag |
| Pan | Middle-drag, or hold `Space` and drag |
| Zoom | Scroll wheel |
| Fit the whole texture | `Home` (while the pointer is over the 2D view) |

Brush size in the 2D view is measured in texels, and there is no symmetry.

### Views and layouts

- **Layout** (or `F2`, `F3`, `F4`): **3D** only, **2D** only, or **3D | 2D** side by side.
- **View:** (drop-down in the menu bar): which channel the 3D view shows. The 2D view has its
  own mode drop-down with **Base color**, **Roughness**, **Metallic**, **Height**, **Normal**,
  **Curvature**, **Layer mask**.
- **Display** (in the Layers panel): **Height → normal** sets how strongly height becomes
  normals in the viewport, and **Show mesh edges (W)** toggles the wireframe.

<!-- screenshot: the full editor window with the menu bar, brush panel, layers panel and viewport labelled -->

---

## 2. Painting

### Tools

The tool buttons at the top of the Brush panel:

| Button | Shortcut | What it does |
|---|---|---|
| **Paint** | `B` | Paints the brush material onto the selected layer |
| **Erase** | `E` | Removes paint from the selected layer |
| **Clone** | `C` | Copies the content of the layer from a source point. Ctrl+click sets the source, then paint. |
| **Smudge** | `U` | Drags the layer's existing content along the stroke. Has a **Smudge strength** slider (default 0.7). |
| **Blur** | `J` | Softens the layer's existing content under the stroke. Has a **Blur radius** slider (default 6, 0.5 to 40). |
| **Eyedropper (I)** | `I` | While on, click the model to copy its color, roughness and metallic into the brush |
| **Polygon fill (G)** | `G` | Fills faces with the brush material (see below) |
| **Path (P)** | `P` | Paints along a curve through points you place (see below) |
| **Decal (K)** | `K` | Projects an image onto the model once (see below) |

The eyedropper is the **Eyedropper (I)** toggle (or `I`). While it is on, click the model to copy
its color, roughness and metallic into the brush.

Pressing `B` (the **Paint** tool) also leaves polygon fill mode.

#### Clone

1. Select the **Clone** tool (`C`).
2. Ctrl+click on the surface to set the source.
3. Paint. The layer's content is copied from the source, following your stroke.

If you paint before setting a source, the status line asks you to Ctrl+click first. In the
Brush panel, **Aligned** keeps the same offset for every stroke, instead of restarting at
the source point. In the 2D view, clone works the same way (Ctrl+click the texture to set the
source), but only with the target set to **Content**, not the mask.

#### Polygon fill

1. Press `G` or click **Polygon fill (G)**.
2. Use the **Fill** mode drop-down. Its options are **Triangle**, **Polygon (element)**,
   **UV island**, **Whole mesh**.
3. Click on the mesh to fill the triangle, part, UV island or whole mesh under the cursor.
   The faces under the cursor are highlighted first.
4. Drag a rectangle to fill every face inside it. With **Shape** set to **Lasso**, hold and
   draw an outline instead; with **Polygon lasso**, click corners and double-click or press
   Enter to close (Esc cancels). Faces whose centre is inside are filled, expanded to the
   fill mode's units. Tick **Skip hidden faces** to leave out faces you can't see. The
   lasso also works in the 2D view, by each face's UV centre. Tick **Pixel accurate**
   (3D view only) to paint exactly the outline instead of whole faces; only surfaces
   you can see take paint.

Paint fills with the brush material. Erase clears the fill. Press `B` to return to the
brush.

Polygon fill is undoable as one step.

#### Path

1. Press `P` or click **Path (P)**.
2. Click on the model to add points. Drag a point to move it; right-click or Alt+click a
   point to delete it; Backspace removes the last one. In the 2D view, clicks add points in
   texture space (a separate path).
3. Tick **Closed** for a loop and set **Taper** to thin the stroke at both ends.
4. Press Enter (or **Paint path on model** / **Paint UV path**) to paint the curve with the
   current brush as one undo step. The path stays, so you can undo, adjust and paint again.
   Esc clears it.

Points are stored on the surface, so you can orbit while placing them. Parts of the curve
behind the model or the camera are skipped.

#### Decal

1. Press `K` or click **Decal (K)**, then **Load image…** (PNG, JPG or TGA; transparent
   areas of the image don't paint).
2. The image floats over the 3D view, half transparent. Drag to move it, Shift+drag or the
   mouse wheel to scale, Ctrl+drag to rotate, or type **Width**, **Height** and **Angle**.
   Orbit the camera to choose the angle it projects from.
3. Choose the **Channels** it writes: **Color (from the image)**, **Roughness** and
   **Metallic** (values from the brush material), **Height** (**Off**, **From brush**, or
   **From image luminance** with an amount and **Invert**) and **Emissive (image color ×)**
   an intensity. Channels left off keep what the layer had.
4. Press Enter or **Apply decal**: one undo step. On a mask target, or on a fill layer,
   only the image's alpha is used.

**Fit to view** resets the placement; **Flip H** and **Flip V** mirror the image. The
image is filtered smoothly when scaled up or down. Decals don't follow brush symmetry.

Only surfaces facing the camera and not hidden behind others take the decal, and the
geometry mask applies. **Remove** drops the image.

#### Geometry mask

The **Geometry mask** section (in the Layers column) limits painting to some parts of the
mesh: brush strokes, smudge, blur, clone, polygon fill and 2D strokes all obey it.

1. Tick **Restrict painting to selection** and choose the **Units**: mesh parts, UV islands
   or materials.
2. Turn on **Add under cursor** (or **Remove under cursor**) and click parts in the 3D view.
   **Select all**, **Clear** and **Invert** work on the whole list. Selected parts are tinted
   while the section is open.
3. Paint. Only the selected parts take paint.

**Hide selected**, **Isolate** (Alt+I) and **Unhide all** (Alt+H) hide parts in the viewport,
to reach the ones behind them. Hidden parts never take paint. The mask is saved with the
project; it is not part of the undo history.

#### Colors

Under the brush color:

- A hex field (`#RRGGBB`) and **H**, **S**, **V** sliders.
- **Recent**: the last 16 colors you painted with. Click one to use it.
- A red hint when the base color is outside the usual PBR range (dielectrics between about
  30 and 240 sRGB, metals brighter than about 180).
- **Palettes…** opens the Palettes window: the built-in **PBR reference** palette and your
  own palettes (create, rename, delete, **Add brush color**, right-click a swatch to remove
  it). Click a swatch to use it; **Set fill layer color** applies it to the selected fill
  layer (undoable). **Import .gpl…** / **Export .gpl…** read and write GIMP palettes, which
  Krita and Inkscape also use.

### Brush settings

These sliders are in the Brush panel, under the tool buttons. Default values are for a new
project.

| Setting | Range | Default | What it does |
|---|---|---|---|
| **Size** | 1 to 600 px (logarithmic) | 40 px | Brush radius on screen. Use `[` and `]` to change it. |
| **Hardness** | 0 to 1 | 0.5 | Soft edge at 0, hard edge at 1 |
| **Flow** | 0.01 to 1 | 0.6 | How much paint builds up inside one stroke |
| **Opacity** | 0 to 1 | 1.0 | The most paint one stroke can put down |
| **Spacing** | 0.02 to 1 | 0.15 | Distance between stamps, relative to brush size |
| **Angle fade** | 0 to 1 | 0.25 | Fades paint on surfaces turned away from the camera |
| **Alpha** | | Round (none) | The brush shape (see [Alphas](#alphas)) |
| **Rotation** | -180° to 180° | 0° | Rotates the alpha. **Follow** turns it along the stroke. |
| **Angle jitter** | 0 to 1 | 0 | Random rotation per stamp |
| **Size jitter** | 0 to 1 | 0 | Random size per stamp |
| **Scatter** | 0 to 2 | 0 | Random offset per stamp, in brush radii |
| **Lazy mouse** | 0 to 200 px | 0 | The brush trails the cursor on a string of this length, for smooth lines |
| **Symmetry** | X, Y, Z toggles | off | Mirrors strokes across the object's symmetry planes |

Further controls are listed below: **Flow jitter** (0 to 1, default 0, random flow per
stamp), **Pen pressure**, and the **Alpha** and **Stencil** sections.

**Variation** shows a preview of a stroke with the current brush, and varies the paint from
stroke to stroke: **Hue**, **Saturation** and **Value** shift the color, **Roughness** and
**Metallic** shift the material, each by a random amount up to the slider (0 to 1). Each
stroke is uniform; the next one gets new values. Tick **Per dab** to give every stamp its
own values instead (paint strokes on content only; smudge, clone, erase and textured
brushes vary per stroke). **Seed** picks a different random
sequence. Presets save these settings.

#### Target: content or mask

The **Target** row chooses what you paint:

- **Content** paints the layer's color, roughness, metallic and height.
- **Mask (M)** paints the layer's mask. Paint reveals, Erase hides. Press `M` to switch.

Fill and adjustment layers have only a mask, so the Target row says that and paints the
mask.

#### Channels

Under the brush settings, the **Channels** section sets what the brush writes. Each channel
has a checkbox:

- **Color**: a color swatch
- **Roughness**: a slider, 0 to 1
- **Metallic**: a slider, 0 to 1
- **Height**: a slider, 0 to 1. 0.5 is flat, above raises, below carves.

Untick a channel to leave it alone. For example, you can paint roughness only, or carve
height only.

The **Presets** section under the channels offers material presets for the brush (Iron,
Steel (polished), Gold, Copper, Aluminium, Rust, Red paint, Black plastic, Rubber, Bone,
Dirt, Dried blood). Each sets color, roughness and metallic.

#### Pen pressure

Under **Brush** extras:

- **Pen pressure**: tick **Size** and/or **Flow** to make pressure change them.
- **Minimum** (0 to 1, default 0.1): size or flow at the lightest touch.
- **Curve** (default 1.0): above 1 needs a harder press.

The line **Pen pressure now** shows the pressure your device sends. A mouse always reports
1.00. Default pen settings can be set in Preferences (see [Preferences](#preferences)).

### Presets

The **Preset** row (in the Brush panel) saves and loads brush setups. A preset stores all
brush settings, the alpha, the paint color and the tool.

- Eight built-in presets: **Hard round**, **Soft airbrush**, **Grunge dirt**, **Scratches**,
  **Spatter**, **Chalk**, **Height bump**, **Eraser**.
- Your own presets are listed under **Saved**.
- To save: type a name in the **Name** box, then click **Save preset**.
- To delete one of your own presets, select it and click **Delete** (built-in presets
  cannot be deleted).

### Alphas

The **Alpha** drop-down sets the brush shape:

- **Round (none)**: a plain round brush.
- Built-in stamps: **Square**, **Spatter**, **Grunge**, **Scratches**.
- Any image: **Load image…**.

Rotation, **Follow**, angle jitter, size jitter and scatter all apply to the alpha.

### Stencils

A stencil is a screen-space image that masks the brush. White paints, black blocks.

1. In the Brush panel, click **Load image…** under the stencil section.
2. Tick **Active** to turn it on.
3. Hold `S` and drag: left-drag moves the stencil, right-drag scales and rotates it.
   Holding `S` takes over painting and orbiting.
4. Use the sliders and checkboxes:
   - **Tile** repeats the image.
   - **Invert** swaps white and black.
   - **Scale** (16 to 4000 px), **Rotation** (-180° to 180°), **Strength**.
   - **Center** moves it to the middle of the view.
   - **Remove** clears it.

Stencils work in the 3D view and in the 2D view. Each view has its own placement.

### Symmetry

Tick **X**, **Y** or **Z** under **Symmetry** to mirror strokes across the object's planes.
Ticks can be combined. While symmetry is on, the 3D view draws the mirror planes as translucent
squares through the **Center**, and a radial axis when **Radial copies** is 2 or more. Symmetry
does not apply to the 2D view; there, **UV mirror** draws the U = 0.5 and V = 0.5 lines.

### Lazy mouse

Set **Lazy mouse** above 0 px to make the brush trail the cursor on an imaginary string.
Smooth curves come out smoother, at the cost of a small lag.

### Straight lines

Shift + click draws a straight line from the end of the last stroke to the click point.

### Painting masks

Use the **Target: Mask (M)** setting to paint a layer's mask instead of its content. Paint
reveals, Erase hides. Mask buttons for the whole layer are in the Layers panel (see
[Layers](#3-layers)).

Layers that are locked cannot be painted. The padlock in the layer row shows the lock
(see [Layers](#3-layers)).

### Smudge and Blur

Smudge and Blur work on the layer's existing content (or mask, when the target is Mask),
in both the 3D and 2D views.

- **Smudge** drags the paint under the brush along the stroke. The **Smudge strength** slider
  sets how much is carried.
- **Blur** softens the paint under the brush. The **Blur radius** slider sets the reach,
  in texels at 1024 px; it scales with the texture size.

<!-- screenshot: the Brush panel with the tool buttons, brush sliders and channel checkboxes labelled -->

---

## 3. Layers

Layers are stacked from bottom to top. The top layer is drawn over the others.

### Layer kinds

| Kind | Buttons | What it holds |
|---|---|---|
| **Paint** | **+ Paint** | Painted color, roughness, metallic and height, plus a mask |
| **Fill** | **+ Fill** | A material (constant color, image or procedural pattern per channel), plus a mask. See [Materials](#4-materials). |
| **Adjustment** | **+ Adjust** | Changes the look of the layers below it: hue, saturation, brightness, contrast, roughness, metallic, levels. Only a mask. |
| **Filter** | **+ Filter** | Blurs or sharpens the layers below, with a mask. Only a mask. |
| **Folder** | **+ Folder** | Groups layers. Folders blend their contents together and then blend the group into the stack. |
| **Imported map** | **Import** menu | A new paint layer from an image file, in one channel: **Base color map…**, **Roughness map…**, **Metallic map…**, **Height map…** |

The tag next to each layer name shows its kind: `paint`, `paint · anchor`, `fill`, `fill · gen`,
`adjust`, `adjust · gen`, `filter`, `folder`.

### Layer buttons

Above the layer list:

- **+ Paint**, **+ Fill**, **+ Adjust**: add a layer above the selected one.
- **Import** > the four channel maps (see above). The tooltip says "New paint layer from an
  image file".
- **Duplicate**: copies the selected layer.
- **Delete**: removes the selected layer.
- **Up** / **Down**: moves the selected layer.

Below the layer list:

- **+ Folder**: adds a folder. Its tooltip says to set a layer's **Folder** in its properties to
  put layers inside.
- **+ Filter**: adds a filter layer.
- **Merge down**: merges the layer into the paint layer below it. This bakes the blend mode,
  opacity and masks into that layer. It needs a paint layer below.
- **Flatten**: replaces the whole stack with one paint layer showing what you see. This is
  undoable.

Every change above is undoable with Ctrl+Z.

### The layer list

Each row shows, left to right:

- An eye checkbox: visibility. **Alt+click** on it solos that layer (hides all the others;
  Alt+click again on it brings the others back).
- A thumbnail.
- The layer name, a selectable button. Click to select. Double-click to rename. Drag to reorder.
- The kind tag.

Drag a layer up or down to reorder it. Drop it inside a folder's rows to place it in that
folder. Folders have an arrow that collapses or expands them.

### Layer properties

With a layer selected, the panel shows:

- **Name**: a text box.
- **Opacity**: 0 to 1.
- **Color blend** (not for adjustment or filter layers): **Normal**, **Multiply**, **Screen**,
  **Overlay**, **Add**.
- **Height**: the checkbox **Add to layers below**. The height of this layer is added to the
  height of the layers below it, instead of replacing it.
- **Folder** (layers inside a folder): a drop-down with **None** and the folder names.
- **Anchor** (paint layers only): see [Anchors](#anchors).
- **Lock**: a padlock button in the layer row. A locked layer can't be painted, have its
  mask changed or be deleted. Locking a folder also locks every layer inside it; those
  layers show a dimmed padlock.

Adjustment, fill and filter layers have their own sections (see below).

### Masks

Every paint, fill, adjustment and filter layer has a mask. It decides where the layer shows.

- Paint into the mask with the **Target: Mask (M)** setting (see [Painting masks](#painting-masks)).
- The **Mask:** row sets the whole mask: **White** (fully visible), **Black** (fully hidden),
  **Invert**.
- A **mask generator** (below) can fill the mask automatically.
- **Effects** combine more generators with the mask (below).

### Mask generators

Mask generators compute a mask from the mesh or from the layers below. Choose one in the
**Mask generator** section of a fill, adjustment or filter layer. The drop-down lists:

The drop-down lists these generators (labels as shown in the editor):

- **None**
- **Edges (wear)**
- **Cavity (dirt)**
- **Top (dust)**
- **Noise**
- **Gradient (height)**
- **AO dirt (baked)**: uses the AO bake.
- **Thickness (baked)**: uses the thickness bake.
- **World gradient**: controls **Axis** (a vector), **Offset** and **Range**.
- **Edge wear (world width)**: controls **Width** (world units, the mesh has radius 1) and
  **AO influence** (uses the AO bake).
- **Light (directional)**: controls **Direction** (a vector) and **Wrap**.
- **Color selection (ID)**: uses the color ID map (see [Color ID maps](#color-id-maps)).
- **Anchor (paint layer)**: uses an anchor layer (see [Anchors](#anchors)).
- **Height blend (stack below)**: shows the layer where its own height rises above the
  height of the layers below it, so a material settles into cracks and joints or sits on
  raised parts. **Height offset** (-1 to 1) moves the threshold, **Sharpness** narrows
  the transition, **Invert** shows the layer where it is lower. Inside a folder, "below"
  means below it inside the folder. The **Dirt in the joints** smart material uses it.
- **Pattern (procedural)**: any procedural pattern (bricks, tiles, scratches, grunge, leaks,
  checker, …) as a mask, with **Scale** and **Object** (triplanar, no seams) or **UV**
  projection. Use it to put a second material in the mortar of bricks, rust in streaks, or
  dirt in grunge.

Most generators share these controls, shown under the drop-down:

- **Level** and **Contrast**
- **Noise scale** and **Noise amount** (breaks up the result with noise)
- **Invert**

When a generator needs a bake that does not exist yet, the panel shows a warning in amber and a
**Bake mesh maps…** button. The color selection generator has its own panel (see
[Color ID maps](#color-id-maps)).

Fill layers and folders can have a generator too. For a folder, the generator and mask
apply to the whole group.

### Effects

Under the generator, **Effects** adds up to three more generators to the same mask. They
run in order, each with its own combine operation:

- **Add effect** adds one. Its tooltip says "A layer holds up to 3 extra effects" when full.
- Each effect has an **On** checkbox, an operation drop-down, an **Opacity** slider, and
  **Up**, **Down**, **Remove** buttons.
- The operations are **Multiply**, **Add**, **Subtract**, **Max**, **Min**, **Replace**.

### Smart masks

The **Smart masks** section of the Materials window holds ready-made mask setups (a generator
and its effects). Click one to give the selected layer that mask, as one undo step:

- **Edge wear (soft)**, **Edge wear (chipped)**, **Cavity dirt** (needs the AO bake, and only
  finds concave areas), **Dust on top**, **Leaks from top**, **Ground dirt**,
  **Scratches on edges**, **Sun-bleached**.

**Save current mask as smart mask** stores the selected layer's setup in your library as a
`.tfmask` file (anchor references are left out). Paint layers and locked layers can't take a
smart mask.

### Mask effects

For painted masks, **Mask > Mask effects…** in the layer's right-click menu applies one of:

- **Blur** (radius in texels), **Levels** (input and output range, gamma), **Grow / shrink**
  (by up to 32 texels), **Sharpen**, and **Gradient** (a linear ramp between two UV points).

With **Live preview** on (the default), the model shows the result while you move the
sliders; nothing changes until **Apply**, which is one undo step. Blur, grow/shrink and
sharpen stay inside each UV island, so they never bleed across seams.

### Anchors

An anchor is a paint layer whose painted content another layer can reuse as a mask.

1. Select a paint layer and tick **Anchor**.
2. On the layer that should use it, choose the **Anchor (paint layer)** generator and pick
   the anchor layer in **Anchor**.
3. Choose what to read in **Read**: **Alpha (painted)**, **Height**, or **Luminance**.

Keep the layer that reads the anchor above the anchor layer. The generator warns
"No anchor layers yet: tick Anchor on a paint layer." when there are none.

<!-- screenshot: the layers panel with a paint layer, a fill layer and a folder, showing the kind tags -->

### Blend modes

Color blend modes apply to paint and fill layers and to folders: **Normal**, **Multiply**,
**Screen**, **Overlay**, **Add**. They blend the layer's color with the layers below.

### Adjustment layers

An adjustment layer changes the layers below it. Its section is labelled **Adjust layers below**.

- **Hue** (-0.5 to 0.5), **Saturation** (0 to 2), **Brightness** (0 to 2), **Contrast** (0 to 2).
- **Roughness** and **Metallic** offsets (-1 to 1).
- **Levels**: a **Target** drop-down (**Color**, **Roughness**, **Metallic**, **Height**),
  then **Input black**, **Input white**, **Gamma**, **Output black**, **Output white**.
- **Gradient map** (collapsed): **Enabled**, **Mix**, colour stops with **Pos**, **+ Stop**,
  **Remove**.
- **Levels (0 = off)** (posterize) and **Threshold** with a **Level**.
- **Reset** returns all the adjustment values to their defaults.

The adjustment is shaped by the layer's mask and generator.

### Filter layers

A filter layer blurs or sharpens everything below it. Choose its **Filter** kind:

- **Blur**: **Radius**
- **Sharpen**: **Radius**, **Strength**
- **Noise**: **Amount**, **Grain size**, **Monochrome**
- **Warp**: **Amount**, **Feature size**
- **Directional blur**: **Length**, **Angle**

Its mask and generator control where it applies.

### Folders

A folder holds layers. To put a layer in a folder, set the layer's **Folder** to the folder,
or drag it into the folder's rows.

- The members of a folder are composited together, then blended into the stack with the
  folder's own **Color blend**, **Opacity**, mask and generator.
- Folders can be nested inside other folders, up to 8 levels deep (the status line says
  "Folders nest at most 8 levels deep" when you try to go further).
- A folder can't be moved into itself. The status line says "A folder can't be moved into itself".
- Locking a folder locks its members too.

### Undo

Every layer change is undoable with **Edit > Undo** (Ctrl+Z) and **Redo** (Ctrl+Shift+Z or
Ctrl+Y): adding, deleting, duplicating, reordering, merging, flattening and property edits.
Painting and polygon fill are undoable too.

Undo history is capped by memory. The default is 1.5 GB of GPU memory. Change it in
Preferences (see [Preferences](#preferences)).

**Edit > History** (Ctrl+H) lists every step by name, newest at the bottom. Click a step to
undo or redo back to it; the steps after it stay available until you change something.

<!-- screenshot: a folder expanded with three member layers and a mask generator open -->

---

## 4. Materials

### Materials window

The **Materials** button in the menu bar opens the Materials window. It has three parts.

- **Material presets**: click one to add a fill layer with that flat color, roughness and
  metallic.
- **Smart materials**: click one to add its layers above the selected layer (one undo step).
  **Load into brush** loads a smart material's first fill layer into the brush.
- **My smart materials**: your saved smart materials, with **Refresh**, **Open file…** (apply a
  `.tfmat` file from anywhere), **Load into brush** and **Delete**.

### Fill layers

A fill layer gives each channel a source:

- The fill has a flat material for **Color**, **Roughness**, **Metallic** and **Height**, with
  a checkbox per channel to switch it on.
- Each channel also has a source: **Constant**, **Image** or **Procedural**.

Under **Images & patterns** (collapsed by default):

- **Image**: choose a loaded image from the list, or **Load…** to add one. The image is
  stored in the project. Colors are used as stored (sRGB).
- **Projection**: **UV**, **Triplanar**, **Planar**, **Spherical** or **Cylindrical**.
  Triplanar has no seams. UV follows the mesh's UV layout and shows seams for patterns. The
  last three have a 3D center, rotation and stretch, and **Fit to mesh**.
- **Tiling**, **Scale**, **Blend sharpness** (Triplanar), **Offset**, **Rotation** (-180° to 180°).
- **Procedural** patterns: **Noise**, **Cells**, **Fractal noise**, with a **Scale** and a
  **Contrast**. A pattern darkens the fill color.
- **Invert** flips a channel.

**Copy to brush** (in the fill section of the Layers panel) copies the fill and its
sources into the brush, so you can paint with it.

**Normal** takes a tangent-space normal map from an image (it has no constant or pattern).
**Strength** scales the tilt, and **DirectX (flip green)** is for maps made for DirectX
(+Y down). Each layer blends its normal with the **Normal** blend mode (replace, by the
mask) or **Combine** (adds detail on top, whiteout). Normals from height and from the
high-poly bake are still added on top in the viewport and the exported normal map.

### Importing a texture set

**File > Import texture set (folder)…** reads a folder of PBR maps, such as a download from
a material library, and lists the sets it found by name; **Import texture set (file)…**
picks one map and imports its set. Importing one adds
a fill layer above the selected layer (one undo step). Maps are recognized by their names:
base color / albedo / diffuse, roughness (or gloss, inverted), metallic, height /
displacement, normal (`NormalDX` / `nor_dx` are flipped for DirectX), emissive, opacity,
and packed ORM or MRA maps. Ambient occlusion and specular maps are skipped.

### Smart materials

A smart material is a set of layers saved as one `.tfmat` file. It can be applied to any
project in one undoable step. Paint layers and painted masks are saved as pixels and
resampled to the project's size; they only line up on a mesh with the same UV layout.

Twelve built-in smart materials:

- **Painted metal (edge wear)**
- **Rusty iron (cavity dirt)**
- **Worn plastic**
- **Dusty surface**
- **Gold**
- **Rubber**
- **Old bricks**
- **Cracked concrete**
- **Wood planks**
- **Scratched steel**
- **Leaking rust**
- **Ceramic tiles**

#### Save a smart material

1. Select a fill or adjustment layer.
2. Under **Save as smart material** in the Materials window, type a **Name**.
3. Choose the scope:
   - **Selected layer**
   - **Selected + layers below:**
   - **All fill and adjustment layers**
4. Click **Save to library**.

Saved materials go to your library folder:

- Windows: `%APPDATA%\TexForge\materials`
- macOS: `~/Library/Application Support/TexForge/materials`
- Linux: `$XDG_DATA_HOME/texforge/materials`, or `~/.local/share/texforge/materials` when
  `XDG_DATA_HOME` is not set

The environment variable `TEXFORGE_MATERIALS` replaces this folder.

Each smart material is saved as `<name>.tfmat`. Saving with the same name replaces the file.

### Brush materials

The brush paints a flat material (the **Channels** section) or the material of a
fill layer ("Copy to brush"). In the Images & patterns section you can give
each brush channel an image or a pattern instead of a flat value, and **Reset to flat**
returns it to plain values.

<!-- screenshot: the Materials window with the smart materials list and the save section -->

---

## 5. Baking

Baking computes maps from the mesh. The mask generators and the export use them.

### AO and thickness bake

Open it with **Texture > Bake mesh maps…**.

- **Maps**: **Ambient occlusion** and **Thickness**.
- **Samples**: the number of directions sampled for the bake (drop-down, "directions").
- **Depth map**: the square size of the depth map used for the bake.
- **Bias**: depth offset against self-shadowing. Raise it if flat areas show speckles.
- **AO distance**: occluders further away than this are ignored. Small values give tight
  contact shadows.
- **Max thickness**: thickness is measured up to this distance.
- **Automatic**: **Bake when a project opens or the mesh changes** (on by default).
- **Bake** starts the bake. A progress bar with **Cancel** shows during the bake.

Baked AO also shades the viewport and drives the **AO dirt** and **Edge wear** generators.
The export can include the baked AO as the **Ambient occlusion (baked)** channel.

Bakes are saved with the project.

### High-poly bake

Bake fine detail from a high-poly mesh onto your low-poly mesh. The section is labelled
**High poly** in the same window.

1. Click **Load high poly…** and choose the high-poly mesh.
2. Set **Front distance** (how far in front of the low surface the ray starts) and
   **Rear distance** (how far behind a high-poly hit may lie). Units are mesh radius, where
   the mesh has radius 1.
3. Tick **Smooth low-poly normals** if the low-poly mesh has hard edges you want softened.
4. Choose the maps under **Maps**:
   - **Normal**: a tangent-space normal map.
   - **AO**: ambient occlusion, with **AO samples** (8 to 256) and **AO distance**.
   - **Curvature**: curvature from the baked normal. It replaces the vertex curvature used by
     **Edges**, **Cavity** and **Edge wear**.
   - **ID**: colors each texel by the high-poly material it hits (or its mesh part). It sets the
     ID source to High poly.
5. Click **Bake high poly maps**. You can cancel during the bake.
6. **Clear normal** removes the baked normal.
7. **Export mesh maps…** writes the baked maps to a folder. Tick **DirectX normals** for the
   DirectX convention.

The baked normal shades the viewport and is combined with painted height in the exported
normal map. It is saved with the project.

### Color ID maps

A color ID map marks parts of the mesh with colors. The **Color selection (ID)** generator uses
it to select areas.

- **Source**: pick where the IDs come from: **None**, **Mesh parts (elements)**, **UV islands**,
  **Materials (from file)**, **Image (loaded)**, or **High poly (baked)**.
- **Load ID map…**: an image whose colors mark the parts (for example, a map baked in Blender
  or Marmoset).
- **Regenerate**: rebuilds the map from the mesh.
- The **Color ID** view mode (View drop-down) shows the map.

To use it:

1. Select a fill or adjustment layer and choose **Color selection (ID)** as its generator.
2. Tick **Add color from mesh** and click the model to add that part's color to **Selected
   colors**. Clicks with it on don't paint.
3. Adjust **Tolerance** and **Softness**.
4. **Clear** empties the selected colors. The **×** beside a color removes it.

If no ID map is loaded, the panel says "No ID image loaded yet." or "No ID map: color selection
generators select nothing."

The color selection generator uses only its colors, tolerance and softness: **Level**,
**Contrast** and **Noise** do not apply to it.

<!-- screenshot: the Bake mesh maps window with the AO settings and the High poly section -->

---

## 6. Viewport

### Environment and lighting

The viewport lights the model with an environment image.

Under **View > Environment & tone** (also in the Display panel):

- **Environment**: **Studio**, **Outdoor sky**, **Neutral**, or **HDRI file** after you load one.
- **Load HDRI…**: loads a `.hdr`, `.exr` or ordinary image. You can also drop one onto the window.
  The **Environment & tone** section has **Browse for HDRI…**, which does the same.
- **Rotation**: turns the environment around the model.
- **Intensity**: multiplies the environment's light.
- **Exposure**
- **Tone mapping**: **ACES**, **Filmic (AgX)**, **Linear**.
- **Background**: **Dark gradient**, **Solid color** (with a **Color**), or **Environment**
  (with **Blur** and **Opacity**).

Default: Studio environment, Dark gradient background, ACES tone mapping, exposure 1.0.

### Shadows and occlusion

Under **Shadows & occlusion**:

- **Shadows** > **Cast by the key light** turns shadows on. Off by default.
  - **Strength** (default 0.85) and **Softness** (default 2.0).
  - **Light** > **Follow the environment** (on by default) takes the light direction from the
    environment. Turn it off to set **Light yaw** and **Light height** by hand.
- **SSAO** > **Darken creases and contacts** turns on screen-space ambient occlusion. It only
  dims the lighting, never the paint. **Radius** (default 0.25, world units) and **Strength**
  (default 1.0).

The **Ambient occlusion (SSAO)** item in the **View** menu toggles SSAO, and **Shadows** toggles
shadows.

### Ground and turntable

Under **Ground & turntable**:

- **Ground** > **Shadow-catcher plane** places a plane at the mesh's lowest point that shows its
  shadow. Painting never hits it. **Shadow opacity** (default 0.6).
- **Faint grid lines** adds a grid to the ground.
- **Turntable** > **Rotate the environment** turns the environment continuously, at **Speed**
  (-90 to 90 degrees per second). The turntable setting is not saved between sessions.

### Camera

Under **Camera** (and the **View** menu):

- **Opacity** (the drop-down next to the view mode): **Cutout** drops texels below half
  opacity, **Blend** shows them see-through, with what's behind showing through and the
  inside of the mesh visible, and **Ignore** draws everything opaque. Painting always hits
  the frontmost surface, even a transparent one. Transparent parts glow with bloom by
  their opacity, and only texels at least half opaque cast shadows.
- **Projection**: **Orthographic (5)** or perspective. Painting works in both.
- **Field of view**: 10° to 100°, in perspective.
- **Frame mesh (F)** fits the mesh to the view.
- Shift + `F` orbits around the point under the cursor.

### Screenshots

**View > Save viewport image…** saves the current viewport as a PNG:

- **Window size (W×H)**
- **2× (W×H)**
- **4K square (3840×3840)**

**Turntable render…** (in the Cameras section) renders the model turning, as PNG frames or as
one animated **GIF** (with **FPS** and optional dithering). A GIF's transparency is on or off
per pixel, so soft edges get a hard outline over a transparent background. The window shows
the estimated size and warns above 100 MB.

### Display settings

The environment, tone mapping, background, shadow, SSAO and ground settings are remembered
between sessions. The turntable is not.

Dragging an `.hdr` or `.exr` file onto the window also loads it as the environment.

### Post effects

Under **Post effects**:

- **Bloom** > **Glow from emissive and bright areas**, with **Threshold**, **Intensity** and
  **Radius**. Emissive surfaces glow around their edges.
- **Vignette** darkens the corners (**amount**, **Softness**).
- **Contrast**, **Saturation**, **Temperature** and **Tint** grade the image.

The viewport's **Emissive** intensity (0 to 16) brightens emissive surfaces without changing
what you painted. Post effects also apply to screenshots and beauty shots; in a beauty shot
with a transparent background, the glow keeps its alpha so it survives compositing.

<!-- screenshot: the viewport with a ground plane, shadows on and the Environment & tone section open -->

---

## 7. Exporting

Open the export window with **File > Export textures…** or Ctrl+E.

### Presets

The **Preset** drop-down offers:

| Preset | Maps |
|---|---|
| **All maps** | Base color, roughness, metallic, ORM, height, normal |
| **Unreal Engine** | Base color, ORM, normal, height. DirectX normals. |
| **Unity (URP / HDRP)** | Base color, metallic + smoothness, normal, height |
| **Godot** | Base color, ORM, normal, height |
| **glTF / Blender** | Base color, ORM, normal |

ORM is occlusion, roughness and metallic packed into one file. The Unity preset's
**Metallic + smoothness (Unity)** map is the one used by that preset.

The **Saved templates** section lists your own templates.

### Templates

A template lists the files to write. Each file has:

- **Name**, **File names** (a pattern), **Normal map** (**OpenGL (Y+)** or **DirectX (Y−)**),
  **Format**, **Layout** (**Gray**, **RGB**, **RGBA**) and bit depth.
- Channels per file: **Base color R**, **G**, **B**, **A**, **Roughness**, **Metallic**,
  **Height**, **Normal X**, **Normal Y**, **Normal Z**, **Ambient occlusion (baked)**,
  **Constant 0**, **Constant 1**. Each channel can be inverted.
- Bit depth: **Auto**, **8 bit**, **16 bit**, **32 bit float**.

Buttons:

- **New custom template**: starts a template you can edit.
- **Add file** adds a file to it. **Remove** deletes one.
- **Save template**: keeps it in your config folder, so it appears under **Saved templates**.
- **Delete saved**: removes a saved template.
- **Save as file…** and **Load file…**: share a template as a JSON file.
- **Back to presets**: leaves template editing.

File name tokens: `$project`, `$mesh`, `$map`, `$convention`, `$size`. The default pattern is
`$project_$map`.

### Output options

- **Format**: **PNG**, **TGA (8-bit)**, **EXR**.
- **Size**: **Project (W×W)** (the project's texture size), or 256, 512, 1024, 2048, 4096.
- **Padding**: **None**, **12 px (default)**, **Infinite**, or a custom number of pixels (up to
  4096). Padding extends each UV island past its edges, so mipmaps and filtering don't show
  seams.
- **Normal map**: **OpenGL (Y+)** or **DirectX (Y−)**, the green-channel convention. Choose the
  one your engine expects. The **Unreal Engine** preset selects DirectX.
- **Emissive intensity** (0 to 16) multiplies the emissive map. EXR keeps values above 1;
  PNG and TGA clip at 1; the glTF export stores it as the emissive strength.
- **Opacity in base color alpha** writes opacity into the alpha of the base color file.
- **glTF** > **Original scale** writes the model in the units of the source file (otherwise
  the normalized size TexForge works in). The glTF base color alpha is always the opacity,
  with the alpha mode (opaque, mask or blend) chosen from what you painted.

### Exporting

- **Export to {folder}**: writes to the folder from the last export.
- **Export to folder…**: pick a folder. The button is disabled until the preset has maps or
  the template has files.
- **Export to {folder}** only appears after your first export, because it needs a folder to
  remember. Until then, the panel says so.

Export settings are saved with the project.

### The texforge-export command line

The `texforge-export` program exports a project without opening the editor. Use it in a build
pipeline:

```bash
texforge-export my.tfproj out/ --template Unreal
```

Options (from the program's usage text):

| Option | What it does |
|---|---|
| `--template <name\|file.json>` | Built-in or user template (see `--list-templates`) |
| `--format png\|tga\|exr` | File format |
| `--depth auto\|8\|16\|32` | Bit depth of every file (32 is float, EXR only) |
| `--size <pixels>` | Output size (default: the project's texture size) |
| `--padding <pixels>\|infinite` | UV padding (default 12) |
| `--normal opengl\|directx` | Normal map convention, for the `maps` list (not templates) |
| `--strength <f>` | Normal strength (default 1) |
| `--list-templates` | Prints the available templates and exits |

Without options, the export settings saved in the project are used.

<!-- screenshot: the export window with the preset drop-down and the output options -->

---

## 8. Projects, files and preferences

### Project files

A project is a folder ending in `.tfproj`. It holds:

- `project.json`: the layer stack, settings, export settings and the list of images.
- The mesh file.
- One PNG per layer texture (height is stored at 16 bits).
- `images/`: images used by fill layers.
- The baked maps (AO, thickness, high-poly maps) and their settings.

Save with **File > Save project** (Ctrl+S). **Save project as…** saves to a new folder.
**Open project…** (Ctrl+O) opens a `.tfproj` folder. **Open recent** lists recent projects.
**Clear list** empties it.

If you have unsaved changes, TexForge asks before you create, open or quit. The dialog offers
**Save**, **Discard** and **Cancel** (Escape also cancels).

**Replace mesh (keep layers)…** swaps the mesh and keeps the layers. **Reload mesh from disk**
re-reads the mesh file the project was started from.

### Supported mesh formats

- **OBJ**
- **glTF** and **GLB**
- **FBX**: binary and ASCII, FBX 7.x. Pivots and geometric offsets are handled. FBX 6 ASCII is not
  supported.

Meshes are scaled to radius 1 and their V texture coordinate is flipped to the usual image
convention. If the mesh has no normals or tangents, they are generated. Vertex colors are
read from all three formats; they show in the **Vertex color** view and can make the Color
ID map.

A mesh without UVs is unwrapped automatically when it loads. **File > Auto unwrap UVs…**
makes new UVs for the current mesh (angle and padding options). Existing paint is laid out
by the old UVs and won't follow, and the step can't be undone (the project is autosaved
first). The unwrapped mesh is written as an OBJ and becomes the project's mesh, so the new
UVs are kept when you save. Charts never overlap themselves in UV space: surfaces that
would fold over (a spiral, a bumpy area) are split, and tiny charts are merged into their
neighbours.

### Autosave and recovery

- TexForge copies unsaved work to a recovery project every few minutes. The default is 3
  minutes (Preferences > **Autosave every**). Set it to 0 to turn autosave off.
- When TexForge starts after a crash, it asks **Recover unsaved work?** with **Recover** or
  **Discard**.
- The recovery copy is removed when you quit cleanly.

### Preferences

Open with **Edit > Preferences…** (Ctrl+,). The window has four tabs.

**Interface**

- **UI scale**: the size of the whole interface.
- **Theme**: **Follow system**, **Dark**, **Light**.

**Files**

- **Autosave every** (0 to 60 minutes; default 3).
- **Recent projects**
- **Default export preset**: the preset that **New project** uses. The normal map convention is
  set in the same place.

**Painting**

- **Texture size** for new projects (512 to 4096; default 2048).
- **Undo memory (GPU)**: 256 to 8192 MB; default 1536 MB (1.5 GB).
- **Pen pressure defaults**: which of **Size** and **Flow** pressure affects, the **Minimum**
  and **Curve**. These are copied into the brush at startup and for each new project.

**Shortcuts**

- Click a binding, then press the new key combination. Escape cancels.
- **Red** bindings are used by more than one action. Both fire.
- **Reset all** and per-action reset.

---

## 9. Keyboard shortcuts

Shortcuts can be changed in **Preferences > Shortcuts**. The defaults are below, taken from the
editor's built-in bindings. In the tables, Ctrl means Ctrl on Linux and Windows, and Cmd on macOS.

#### Tools and brush

| Action | Default | Description |
|---|---|---|
| Paint tool | `B` | Paint tool (also leaves fill mode) |
| Erase tool | `E` | Erase tool |
| Clone tool | `C` | Clone tool (Ctrl+click sets the source) |
| Smudge tool | `U` | Smudge tool |
| Blur tool | `J` | Blur tool |
| Eyedropper | `I` | Eyedropper: pick the material under the cursor |
| Polygon fill mode | `G` | Polygon fill mode (toggle) |
| Path tool | `P` | Path tool (Enter paints the path) |
| Decal tool | `K` | Decal tool (Enter applies the decal) |
| Stencil | `S` (hold) | Hold and drag to move the stencil (right drag scales and rotates) |
| Paint content / mask | `M` | Paint content / mask (toggle) |
| Brush smaller | `[` | Brush smaller |
| Brush larger | `]` | Brush larger |

#### Edit and files

| Action | Default | Description |
|---|---|---|
| Undo | Ctrl+`Z` | Undo |
| Redo | Ctrl+Shift+`Z` | Redo |
| Redo (alternate) | Ctrl+`Y` | Redo (alternate) |
| New project | Ctrl+`N` | New project |
| Open project | Ctrl+`O` | Open project |
| Save project | Ctrl+`S` | Save project |
| Export textures | Ctrl+`E` | Export textures |
| Save project as… | Ctrl+Shift+`S` | Save project as… |
| Preferences | Ctrl+`,` | Preferences |

#### Viewport and views

| Action | Default | Description |
|---|---|---|
| Frame the mesh | `F` | Frame the mesh |
| Frame the mesh (also fits the 2D view when hovered) | `Home` | Frame the mesh (also fits the 2D view when hovered) |
| Orbit around the point under the cursor | Shift+`F` | Orbit around the point under the cursor |
| Orthographic / perspective | `5` | Toggle orthographic / perspective |
| Wireframe | `W` | Toggle wireframe |
| Front view | `1` | Front view |
| Right view | `3` | Right view |
| Top view | `7` | Top view |
| Back view | Ctrl+`1` | Back view (opposite of front) |
| Left view | Ctrl+`3` | Left view (opposite of right) |
| Bottom view | Ctrl+`7` | Bottom view (opposite of top) |
| 3D view only | `F2` | 3D view only |
| 2D texture view only | `F3` | 2D texture view only |
| 3D and 2D side by side | `F4` | 3D and 2D side by side |
| 2D view: hold and drag to pan | `Space` (hold) | 2D view: hold and drag to pan |
| Controls window | `F1` | Controls window |
| Isolate selected parts | Alt+`I` | Geometry mask: hide everything but the selected parts |
| Unhide all parts | Alt+`H` | Geometry mask: show every part again |

Not in the table, and fixed:

- Shift + click: a straight line from the last stroke.
- Alt + click on a layer's eye: solo that layer.
- Ctrl + click (Clone tool, or the 2D view): set the clone source.
- Right-drag or Alt + left-drag in the 3D view: orbit.
- Middle-drag: pan. Scroll: zoom.

The **Help > Controls** window lists the same keys.

---

## 10. Coming from Substance Painter

### Concept map

| Substance Painter | TexForge | Notes |
|---|---|---|
| Project (`.spp`) | Project (`.tfproj` folder) | A folder with JSON, the mesh and PNGs |
| Texture set | One material per mesh | There are no texture sets yet (see below) |
| Import a material (texture set) | **File > Import texture set** | Becomes a fill layer |
| Mesh import | **File > New project…**, **Replace mesh** | OBJ, glTF/GLB, FBX |
| Paint layer | Paint layer | Color, roughness, metallic, height and a mask |
| Fill layer | Fill layer | Constant, image or procedural source per channel |
| Adjustment layer | Adjustment layer | Hue, saturation, brightness, contrast, levels |
| Filter layer | Filter layer | Blur, sharpen, noise, warp, directional blur |
| Group | Folder | Nested folders, with their own blend mode and mask |
| Blend modes | Color blend | Normal, Multiply, Screen, Overlay, Add |
| Layer mask | Mask | Paint or generate |
| Mask generators (Edges, Cavity, Ambient occlusion, World space) | Mask generators | Edges (wear), Cavity (dirt), AO dirt, Thickness, World gradient, Edge wear, Light |
| Effects on a mask | Effects | Up to 3 extra generators per layer |
| Anchor points | Anchor | A paint layer's content reused as a mask |
| Smart material | Smart material (`.tfmat`) | Fill and adjustment layers only |
| Smart masks / material library | Materials window | Presets, smart materials, saved to your library |
| Brush presets | Brush presets | Eight built-ins plus your own |
| Alphas | Brush alphas | Built-in stamps or any image |
| Stencil | Stencil | Screen-space image, with tile, invert, scale, rotation |
| Clone | Clone tool | Ctrl+click for the source |
| Smudge, blur | Smudge (`U`), Blur (`J`) | Both in 3D and 2D |
| Polygon fill | Polygon fill (`G`) | Triangle, polygon (element), UV island, whole mesh |
| Symmetry | Symmetry X / Y / Z | |
| Lazy mouse | Lazy mouse | |
| Pen pressure | Pen pressure | Size and/or flow |
| Bake mesh maps | Bake mesh maps… | AO, thickness, high-poly normal, AO, curvature, ID |
| Color ID / ID map | Color ID map and Color selection (ID) | Also from vertex colors |
| Geometry mask, hide | Geometry mask section | Parts, UV islands or materials; Alt+I, Alt+H |
| Path tool | Path tool (`P`) | |
| Auto unwrap | File > Auto unwrap UVs… | Also automatic for meshes without UVs |
| Viewport HDRI | Environment and HDRI file | `.hdr` and `.exr` |
| Export presets | Export presets and templates | Unreal, Unity, Godot, glTF |
| Export settings / padding | Output options | PNG, TGA, EXR; padding; normal map |
| Command-line export | `texforge-export` | |
| Viewport screenshot | View > Save viewport image… | |

### What does not exist yet

These features are missing or unfinished. The project's roadmap is in `TODO.md`.

- **Texture sets and multiple materials per mesh.** A project has one material for the whole
  mesh. There are no separate sets.
- **UDIMs.** Not supported.
- **Stacked anchors with different sources.** Extra Anchor generators on one mask must read
  the same kind of source (alpha/luminance or height) as the first one.
- **Dirty-rect painting** (faster 4096² strokes) is not done, so large strokes at 4096² can be slow.

Also note:

- Folders deeper than 8 levels composite flat.
- Non-Normal folder blend modes are approximate for groups of several layers.
- Merge down needs a paint layer below the selected layer.
- The thickness bake is approximate for meshes with holes. The Light generator casts no shadows.

---

## 11. Troubleshooting

### Linux: no Vulkan driver

TexForge uses Vulkan on Linux. If it fails to start with a GPU error, install a Vulkan
driver for your graphics card (for example Mesa for AMD and Intel, or the NVIDIA driver for
NVIDIA). On Debian or Ubuntu, the `mesa-vulkan-drivers` and `libvulkan1` packages provide Vulkan.

### macOS: "cannot be opened" (unsigned build)

The macOS builds are not signed or notarized, so Gatekeeper may refuse to open them. Either:

- right-click the file, choose **Open**, and confirm once, or
- remove the quarantine flag in a terminal:

  ```bash
  xattr -d com.apple.quarantine texforge texforge-export
  ```

### GPU memory at 4096²

A paint layer takes about 52 MB at 2048². At 4096² it takes about four times as much (roughly
200 MB per paint layer), and every layer adds to that. If painting or the viewport gets slow
or runs out of memory:

- use a smaller texture size (**Texture > 2048 × 2048**),
- remove layers you no longer need, or **Flatten** the stack,
- lower the **Undo memory (GPU)** limit in Preferences (the default is 1536 MB), and
- close other programs that use the GPU.

### Painting is slow on large textures

Large brushes at 4096² are the slowest case, and dirty-rect painting is not done yet (see
[Coming from Substance Painter](#10-coming-from-substance-painter)). Work at 2048² or smaller,
and switch to the full size for the final export.

### A layer won't paint

- The layer may be locked. Its padlock in the layer row shows the state. Click the padlock to
  unlock it.
- Fill and adjustment layers have only a mask. Their Target row shows "Mask (fill and adjustment
  layers only have a mask)", and painting changes the mask.

### Reporting a bug

Please open an issue at the project's GitHub repository:
`https://github.com/QuietTR55/texforge`.

Include:

- your operating system and graphics driver,
- the steps that led to the problem,
- what you expected and what happened,
- a screenshot if the problem is visual,
- the project folder, if you can share it, or a smaller project that shows the problem.

If TexForge crashed, the recovery copy from the last autosave is offered on the next start.
