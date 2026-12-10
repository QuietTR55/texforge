# User guide review notes (for developers)

Notes gathered while writing `docs/USER_GUIDE.md`. Each item cites the code it came from.
Items are things that are unclear, inconsistent, stale, or missing.

## Stale or contradictory project docs

1. **Anchors are listed as not done, but they exist.** `TODO.md` ("Next: Anchors") and the README
   roadmap say anchors are unimplemented. The code has `MaskGenerator::Anchor`
   ("Anchor (paint layer)", `src/document.rs`), an "Anchor" checkbox on paint layers
   (`src/app.rs`), and the anchor controls in `src/app/masks.rs`.
2. **High-poly AO, curvature and ID bakes are listed as not done, but the UI has them.**
   `TODO.md` and the README roadmap say only the normal bake exists. `src/app/bake.rs`
   (around lines 184 to 192) shows Curvature and ID checkboxes and AO samples/distance sliders
   in the High poly section, and `Bake high poly maps` is enabled for them.
3. **Undo memory location.** The README says the 1.5 GB undo budget is set in the Edit menu.
   The Edit menu only has Undo, Redo and Preferences. The setting is in Preferences > Painting,
   labelled "Undo memory (GPU)" (`src/app/preferences.rs`).
4. **Tone mapping name.** The README says "Filmic"; the UI says "Filmic (AgX)".
5. **Stale hard-coded label.** The export padding option is labelled "12 px (default)"
   (`src/app/export.rs`), but the default is `Padding::ENGINE`, which comes from `DILATE_RADIUS`
   (`src/engine.rs`). Change the label to read the constant, or it will go stale.
   Fixed: the label comes from `Padding::label`, which marks `Padding::ENGINE`.

## Inconsistent labels

Fixed. 6. **Polygon fill naming.** The toggle is "Polygon Fill (G)" (`src/app/fill.rs`, title case). The
   shortcut description says "Polygon fill mode (toggle)", and the README says "Polygon fill".
   Pick one.
Fixed. 7. **Eyedropper naming.** The shortcut is described as "Eyedropper: pick the material under the
   cursor", the button is "Pick (I)", and its tooltip says it copies color, roughness and metallic
   (not height). Pick one name and make the tooltip match.
Fixed. 8. **Two "pick" modes.** The brush has "Pick (I)" and the color-selection generator has "Pick".
   Both change what a click on the model does. The tooltips explain this, but the names collide.
Fixed. 9. **"Paint with" vs "Pick up as brush material".** The Materials window uses "Paint with" for a
   smart material's first fill layer, and the layer panel uses "Pick up as brush material" for a
   fill layer with its sources. They do similar things and read as synonyms.
Fixed. 10. **Duplicate controls.** "Load HDRI…" appears in the View menu and again in "Environment & tone".
    "Frame mesh   F / Home" in the View menu and "Frame mesh (F)" in the Camera section use
    different key text.
11. **Bake units.** The "Samples" drop-down shows "N directions", but the label says "Samples".
    "AO distance" and "Max thickness" say "relative to the mesh radius" only in tooltips.
12. **Height row.** The layer properties show a "Height" label next to a checkbox "Add to layers
    below". The label does not say what the checkbox does until you read the rest of the sentence.
Fixed. 13. **Folder lock.** (The tooltip now says folder locks don't cover members.) The padlock tooltip says "Locked: no painting, mask changes or deletion". It
    does not say that locking a folder does not lock its members (a known limit in `TODO.md`).

## Confusing behaviour

Fixed (verified): 14. **Clone tool in the 2D view.** Clone works in the 2D view (`uv_clone_start` in `src/app/uvview.rs`); the guide and TODO.md were out of date. The Clone button stays active in the 2D layout and the status
    line asks for a Ctrl+click source, but `TODO.md` says clone does not work in the 2D view.
    Either disable the tool there or say so in the UI.
Fixed. 15. **Export button depends on history.** "Export to {folder}" only appears after one export has
    picked a folder (`src/app/export.rs`). Nothing explains this, and the disabled "Export to
    folder…" has no tooltip.
16. **Reload mesh from disk** is disabled unless the mesh came from a file, with no tooltip
    explaining why (`src/app.rs`, File menu).
17. **Normal convention in Preferences.** The Preferences note says "the normal map convention is
    set there too", but the Files tab has no normal-map control. It is set indirectly through the
    export preset.
18. **Blur reach.** The Brush Blur slider says "In texels at 1024 px"; Filter layers say "px@1024";
    the Brush slider reaches only 40 (`TODO.md` notes it may feel weak at low resolution).
19. **Preset-driven export.** Choosing a preset resets the maps and drops any custom template
    (`Preset::apply` sets `template = None`). The UI does not warn about it.

## Missing or expected but not present

Fixed. 20. **No shortcuts for layer actions.** (Add paint, fill, duplicate, delete, merge down, flatten, save as, and bookmarks 1 to 9.) Add paint/fill/adjust layer, duplicate, delete, merge down,
    flatten and folder creation have no default keys. "Save project as…" has none either.
21. **Emissive and opacity channels** are absent from the brush channels, the layer properties and
    the export templates. These are expected by artists coming from Substance Painter (`TODO.md`).
22. **Texture sets and UDIMs** are absent. There is no UI hint that the project has one material
    for the whole mesh.
23. **Manual test gaps.** `TODO.md` ("Needs a human") lists many panels that have only been
    launched under Xvfb. Treat the guide's UI labels as verified against the code, not against a
    running editor.
