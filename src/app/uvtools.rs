//! UV inspection in the editor: the seam overlay toggle and the "UV info" section (Display
//! panel), the UV island hover in the 3D viewport, and the island tint and tooltip in the UV
//! view. The numbers come from `Engine::uv_stats`; the GPU work is in `engine/uvtools.rs`.

use super::*;
use texforge::mesh_topology::FillMode;

#[derive(Default)]
pub struct UvToolsUi {
    /// Draw the UV seams over the 3D viewport.
    pub seams: bool,
    /// Tint the UV island under the cursor in the 3D viewport.
    pub island_hover: bool,
    /// The island the viewport highlight currently shows.
    shown: Option<u32>,
}

const ISLAND_TINT_3D: [f32; 4] = [0.25, 0.6, 1.0, 0.45];

impl TexForgeApp {
    /// Display panel: the seam and island-hover toggles, and the UV statistics.
    pub(super) fn uv_display_ui(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.uvt.seams, "Show UV seams").on_hover_text(
            "Lines where the UV layout is cut: borders, and edges whose two faces disagree on their UV.",
        );
        ui.checkbox(&mut self.uvt.island_hover, "UV island hover (3D)").on_hover_text(
            "Tints the UV island under the cursor. The 2D UV view always shows the island under the cursor.",
        );
        ui.collapsing("UV info", |ui| {
            let s = self.engine.uv_stats();
            egui::Grid::new("uv_info").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                let rows = [
                    ("Islands", s.islands.to_string()),
                    ("UV coverage", format!("{:.1}% of 0-1", s.coverage_pct)),
                    ("Overlapping UVs", format!("{:.2}% of covered", s.overlap_pct)),
                    ("Faces outside 0-1", s.oob_faces.to_string()),
                    ("Flipped faces", s.flipped_faces.to_string()),
                ];
                for (k, v) in rows {
                    ui.label(k);
                    ui.label(v);
                    ui.end_row();
                }
            });
        });
    }

    /// Before the fill tool's input: tints the UV island under the cursor (`px` in viewport
    /// pixels) while island hover is on and the fill tool is off. Clears its own highlight
    /// otherwise, so it never touches the fill tool's.
    pub(super) fn uv_island_hover_3d(&mut self, px: Option<[f32; 2]>, size: (u32, u32)) {
        let face = match (self.uvt.island_hover && !self.fill.active, px) {
            (true, Some(c)) => {
                let (origin, dir) = self.cam.ray(c[0], c[1], size.0 as f32, size.1 as f32);
                self.engine.mesh.raycast(origin, dir).map(|h| h.triangle)
            }
            _ => None,
        };
        let island = face.and_then(|f| self.engine.mesh.uv_island_of(f));
        if island == self.uvt.shown {
            return;
        }
        self.uvt.shown = island;
        match face {
            Some(f) if island.is_some() => {
                let faces = self.engine.mesh.fill_faces(FillMode::UvIsland, f);
                self.engine.set_highlight(Some(&faces));
            }
            _ => self.engine.set_highlight(None),
        }
    }

    /// After `render_viewport`: draws the seam overlay and the island tint.
    pub(super) fn uv_tools_draw_3d(&mut self) {
        if self.uvt.seams {
            self.engine.draw_seams([0.2, 1.0, 0.9, 0.9]);
        }
        if self.uvt.shown.is_some() && !self.fill.active {
            self.engine.draw_highlight(ISLAND_TINT_3D);
        }
    }

    /// UV view: tints the island under the pointer (`hover` in points) and shows its numbers
    /// next to the cursor.
    pub(super) fn uv_island_overlay_2d(&self, painter: &egui::Painter, rect: egui::Rect, ppp: f32, hover: Option<Pos2>) {
        let Some(p) = hover else { return };
        let uv = self.uv.view.px_to_uv([(p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp]);
        let stats = self.engine.uv_stats();
        let Some(island) = stats.island_at(uv) else { return };
        let mesh = &self.engine.mesh;
        let to_pt = |uv: [f32; 2]| {
            let s = self.uv.view.uv_to_px(uv);
            Pos2::new(rect.min.x + s[0] / ppp, rect.min.y + s[1] / ppp)
        };
        let col = Color32::from_rgba_unmultiplied(255, 170, 40, 80);
        let mut tint = egui::Mesh::default();
        for f in 0..mesh.triangle_count() {
            if mesh.uv_island_of(f) != Some(island) {
                continue;
            }
            let base = tint.vertices.len() as u32;
            for v in texforge::uv_stats::face_uv(mesh, f) {
                tint.colored_vertex(to_pt(v), col);
            }
            tint.add_triangle(base, base + 1, base + 2);
        }
        painter.add(egui::Shape::mesh(tint));
        if let Some(info) = stats.island_info.get(island as usize) {
            let text = format!(
                "Island {island} · {} faces · {:.2}% of UV · density {:.2}x median",
                info.faces, info.uv_area_pct, info.density_rel
            );
            painter.text(p + Vec2::new(14.0, 14.0), egui::Align2::LEFT_TOP, text, egui::FontId::proportional(13.0), Color32::WHITE);
        }
    }
}
