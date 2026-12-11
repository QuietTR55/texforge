//! Camera bookmarks (saved per project), smooth camera moves, and the turntable and beauty
//! render windows. Renders go through `Engine::render_viewport_image`, which leaves painting
//! alone, so a render never changes what a later stroke paints.

use super::*;
use texforge::camera::{blend, CameraBookmark};
use texforge::turntable::{frame_file_name, gif_estimate_bytes, turntable_camera, turntable_settings, GifWriter, TurntableFormat, GIF_WARN_BYTES};

/// Length of a bookmark move, in seconds.
const TWEEN_SECS: f64 = 0.3;
/// Frames rendered per UI frame, so the window stays responsive during a turntable.
const FRAMES_PER_TICK: u32 = 2;

pub(super) struct CamState {
    pub bookmarks: Vec<CameraBookmark>,
    /// Bookmark being renamed and its draft name.
    rename: Option<(usize, String)>,
    /// A move in progress: from, to, and the egui time it started.
    tween: Option<(OrbitCamera, OrbitCamera, f64)>,
    /// Bookmarks or references changed since the last save.
    pub meta_dirty: bool,
    turntable: TurntableUi,
    beauty: BeautyUi,
}

impl Default for CamState {
    fn default() -> Self {
        CamState {
            bookmarks: Vec::new(),
            rename: None,
            tween: None,
            meta_dirty: false,
            turntable: TurntableUi { open: false, frames: 72, size: 1024, rotate_env: false, format: TurntableFormat::Png, fps: 24, dither: true, transparent: false, job: None },
            beauty: BeautyUi { open: false, size: 4096, transparent: false },
        }
    }
}

struct TurntableUi {
    open: bool,
    frames: u32,
    size: u32,
    rotate_env: bool,
    format: TurntableFormat,
    fps: u32,
    dither: bool,
    transparent: bool,
    job: Option<TurntableJob>,
}

/// A turntable render in progress: frames `next..frames` are still to do.
struct TurntableJob {
    base: OrbitCamera,
    settings: ViewSettings,
    rotate_env: bool,
    frames: u32,
    size: u32,
    /// Frame folder (PNG) or the GIF file.
    out: PathBuf,
    next: u32,
    /// The open GIF, when the output is a GIF.
    gif: Option<GifWriter>,
    transparent: bool,
}

struct BeautyUi {
    open: bool,
    size: u32,
    transparent: bool,
}

impl TexForgeApp {
    /// The camera items of the View menu.
    pub(super) fn cams_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Turntable render…").clicked() {
            self.cams.turntable.open = true;
            ui.close();
        }
        if ui.button("Beauty shot…").clicked() {
            self.cams.beauty.open = true;
            ui.close();
        }
        if ui.checkbox(&mut self.refs.open, "Reference images").clicked() {
            ui.close();
        }
    }

    /// The "Cameras" section of the Display panel.
    /// Moves the camera to bookmark `slot` (0 = bookmark 1), as Ctrl+Alt+1..9 do.
    pub(super) fn recall_bookmark(&mut self, slot: usize, ctx: &egui::Context) {
        let Some(bm) = self.cams.bookmarks.get(slot) else {
            self.status = format!("No camera bookmark {}", slot + 1);
            return;
        };
        let (target, name) = (bm.camera(), bm.name.clone());
        let now = ctx.input(|i| i.time);
        self.cams.tween = Some((self.cam, target, now));
        self.status = format!("Camera bookmark {}: {name}", slot + 1);
        ctx.request_repaint();
    }

    pub(super) fn bookmarks_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Cameras", |ui| {
            let now = ui.input(|i| i.time);
            let mut go = None;
            let mut delete = None;
            let mut start_rename = None;
            let mut finish_rename = false;
            for (i, bm) in self.cams.bookmarks.iter().enumerate() {
                ui.horizontal(|ui| {
                    if let Some((_, draft)) = self.cams.rename.as_mut().filter(|(idx, _)| *idx == i) {
                        let edit = ui.text_edit_singleline(draft);
                        if edit.lost_focus() {
                            finish_rename = true;
                        } else {
                            edit.request_focus();
                        }
                    } else {
                        if ui.button(&bm.name).on_hover_text("Move to this view").clicked() {
                            go = Some(i);
                        }
                        if ui.small_button("Rename").clicked() {
                            start_rename = Some((i, bm.name.clone()));
                        }
                        if ui.small_button("×").on_hover_text("Delete this bookmark").clicked() {
                            delete = Some(i);
                        }
                    }
                });
            }
            if finish_rename {
                if let Some((i, draft)) = self.cams.rename.take() {
                    let name = draft.trim();
                    if !name.is_empty() && i < self.cams.bookmarks.len() {
                        self.cams.bookmarks[i].name = name.to_owned();
                        self.cams.meta_dirty = true;
                    }
                }
            }
            if let Some(r) = start_rename {
                self.cams.rename = Some(r);
            }
            if let Some(i) = delete {
                self.cams.bookmarks.remove(i);
                self.cams.rename = None;
                self.cams.meta_dirty = true;
            }
            if let Some(i) = go {
                let target = self.cams.bookmarks[i].camera();
                self.cams.tween = Some((self.cam, target, now));
                ui.ctx().request_repaint();
            }
            if ui.button("Add current view").clicked() {
                let name = format!("View {}", self.cams.bookmarks.len() + 1);
                self.cams.bookmarks.push(CameraBookmark::capture(&name, &self.cam));
                self.cams.meta_dirty = true;
            }
        });
    }

    /// Per-frame work for the camera moves and the render windows.
    pub(super) fn cams_windows(&mut self, ctx: &egui::Context) {
        self.camera_tween(ctx);
        self.turntable_tick(ctx);
        self.turntable_window(ctx);
        self.beauty_window(ctx);
    }

    fn camera_tween(&mut self, ctx: &egui::Context) {
        let Some((from, to, start)) = self.cams.tween else { return };
        let now = ctx.input(|i| i.time);
        let t = ((now - start) / TWEEN_SECS).clamp(0.0, 1.0) as f32;
        let eased = t * t * (3.0 - 2.0 * t);
        self.cam = blend(&from, &to, eased);
        if t >= 1.0 {
            self.cams.tween = None;
        } else {
            ctx.request_repaint();
        }
    }

    fn turntable_tick(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.cams.turntable.job.take() else { return };
        for _ in 0..FRAMES_PER_TICK {
            if job.next >= job.frames {
                let done = job.gif.take().map(|g| g.finish()).unwrap_or(Ok(()));
                self.status = match done {
                    Ok(()) => format!("Rendered {} turntable frames to {}", job.frames, job.out.display()),
                    Err(e) => format!("Turntable GIF failed: {e}"),
                };
                return;
            }
            let cam = turntable_camera(&job.base, job.next, job.frames);
            let settings = turntable_settings(&job.settings, job.next, job.frames, job.rotate_env);
            let image = self.engine.render_viewport_image_with(&cam, job.size, job.size, &settings, job.transparent);
            let written = match &mut job.gif {
                Some(gif) => gif.push(&image).map_err(|e| e.to_string()),
                None => image.save(job.out.join(frame_file_name(job.next))).map_err(|e| e.to_string()),
            };
            if let Err(e) = written {
                self.status = format!("Turntable stopped: {e}");
                return;
            }
            job.next += 1;
        }
        self.cams.turntable.job = Some(job);
        ctx.request_repaint();
    }

    fn turntable_window(&mut self, ctx: &egui::Context) {
        if !self.cams.turntable.open {
            return;
        }
        let max = self.engine.max_render_size();
        let mut open = true;
        let mut start = false;
        let mut cancel = false;
        egui::Window::new("Turntable render").open(&mut open).resizable(false).show(ctx, |ui| {
            let t = &mut self.cams.turntable;
            if let Some(job) = &t.job {
                ui.label(format!("Rendering frame {} of {}…", job.next + 1, job.frames));
                ui.add(egui::ProgressBar::new(job.next as f32 / job.frames as f32).show_percentage());
                cancel = ui.button("Cancel").clicked();
                return;
            }
            egui::Grid::new("turntable_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Frames");
                ui.add(egui::Slider::new(&mut t.frames, 2..=360));
                ui.end_row();
                ui.label("Size");
                ui.add(egui::Slider::new(&mut t.size, 256..=max.min(4096)).suffix(" px"));
                ui.end_row();
                ui.label("Environment");
                ui.checkbox(&mut t.rotate_env, "Turn the environment too");
                ui.end_row();
            });
            egui::Grid::new("turntable_format").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Output");
                egui::ComboBox::from_id_salt("turntable_format_combo")
                    .selected_text(match t.format {
                        TurntableFormat::Png => "PNG frames",
                        TurntableFormat::Gif => "Animated GIF",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut t.format, TurntableFormat::Png, "PNG frames");
                        ui.selectable_value(&mut t.format, TurntableFormat::Gif, "Animated GIF");
                    });
                ui.end_row();
                if t.format == TurntableFormat::Gif {
                    ui.label("FPS");
                    ui.add(egui::Slider::new(&mut t.fps, 5..=60));
                    ui.end_row();
                    ui.label("Dither");
                    ui.checkbox(&mut t.dither, "Ordered dither (less banding)");
                    ui.end_row();
                    ui.label("Background");
                    ui.checkbox(&mut t.transparent, "Transparent").on_hover_text(
                        "GIF alpha is 1-bit: pixels are either fully transparent or opaque (half opacity is the cut). \
                         Some viewers show a white or black background instead.",
                    );
                    ui.end_row();
                }
            });
            if t.format == TurntableFormat::Gif {
                let bytes = gif_estimate_bytes(t.size, t.size, t.frames);
                ui.label(RichText::new(format!("Estimated GIF size: up to {} MB", bytes >> 20)).small());
                if bytes > GIF_WARN_BYTES {
                    ui.colored_label(egui::Color32::from_rgb(230, 170, 60), "This GIF will be huge. Use fewer frames or a smaller size, or choose PNG frames.");
                }
            }
            let hint = match t.format {
                TurntableFormat::Png => "Orbits the current view through one full turn. Frames are PNG files.",
                TurntableFormat::Gif => "Orbits the current view through one full turn into one looping GIF.",
            };
            ui.label(RichText::new(hint).small().weak());
            let button = match t.format {
                TurntableFormat::Png => "Choose folder and render…",
                TurntableFormat::Gif => "Choose file and render…",
            };
            if ui.button(button).clicked() {
                start = true;
            }
        });
        if cancel {
            // A cancelled GIF is incomplete, so its file goes too.
            if let Some(job) = self.cams.turntable.job.take() {
                if job.gif.is_some() {
                    let _ = std::fs::remove_file(&job.out);
                }
            }
            self.status = "Turntable render cancelled".into();
        }
        if start {
            let t = &self.cams.turntable;
            let (format, fps, dither, transparent) = (t.format, t.fps, t.dither, t.transparent);
            let out = match format {
                TurntableFormat::Png => rfd::FileDialog::new().set_title("Folder for the turntable frames").pick_folder(),
                TurntableFormat::Gif => rfd::FileDialog::new()
                    .set_title("Save turntable GIF")
                    .set_file_name("turntable.gif")
                    .add_filter("GIF image", &["gif"])
                    .save_file(),
            };
            if let Some(out) = out {
                let gif = match format {
                    TurntableFormat::Png => Ok(None),
                    TurntableFormat::Gif => GifWriter::create(&out, fps, dither).map(Some),
                };
                match gif {
                    Ok(gif) => {
                        let t = &self.cams.turntable;
                        self.cams.turntable.job = Some(TurntableJob {
                            base: self.cam,
                            settings: self.view,
                            rotate_env: t.rotate_env,
                            frames: t.frames,
                            size: t.size,
                            out,
                            next: 0,
                            gif,
                            transparent: transparent && format == TurntableFormat::Gif,
                        });
                        self.status = "Rendering turntable…".into();
                    }
                    Err(e) => self.status = format!("Turntable could not start: {e}"),
                }
            }
        }
        self.cams.turntable.open = open;
    }

    fn beauty_window(&mut self, ctx: &egui::Context) {
        if !self.cams.beauty.open {
            return;
        }
        let max = self.engine.max_render_size();
        let mut open = true;
        let mut save = false;
        egui::Window::new("Beauty shot").open(&mut open).resizable(false).show(ctx, |ui| {
            let b = &mut self.cams.beauty;
            ui.add(egui::Slider::new(&mut b.size, 512..=max).logarithmic(true).suffix(" px wide"));
            ui.checkbox(&mut b.transparent, "Transparent background");
            ui.label(RichText::new("One high-resolution render of the current view, with shadows and SSAO on. The editor view is unchanged.").small().weak());
            if ui.button("Render and save…").clicked() {
                save = true;
            }
        });
        if save {
            let width = self.cams.beauty.size.min(max);
            let transparent = self.cams.beauty.transparent;
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Save beauty shot")
                .set_file_name("beauty.png")
                .add_filter("PNG image", &["png"])
                .save_file()
            {
                let (vw, vh) = self.engine.viewport_size();
                let height = ((width as f32 * vh as f32 / vw.max(1) as f32).round() as u32).clamp(1, max);
                let mut settings = self.view;
                settings.shadows = true;
                settings.ssao = true;
                let image = self.engine.render_viewport_image_with(&self.cam, width, height, &settings, transparent);
                self.status = match image.save(&path) {
                    Ok(()) => format!("Saved {} ({width}×{height})", path.display()),
                    Err(e) => format!("Couldn't save the image: {e}"),
                };
            }
        }
        self.cams.beauty.open = open;
    }
}
