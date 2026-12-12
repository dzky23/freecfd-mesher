//! Image input: region overlay, painting and polygon tools, boundary patches.

use crate::{App, ImageState, Lang, Tool};
use eframe::egui::{self, Color32, Pos2, RichText};
use fcm_core::image2d::{self, Labels, OUTSIDE};
use fcm_core::project::*;

/// Roles and names per label as stored in the project (colour → role).
pub fn color_roles(l: &Labels) -> Vec<ColorRole> {
    (0..l.n_labels()).map(|i| ColorRole { color: l.colors[i], name: l.names[i].clone(), role: l.roles[i] }).collect()
}

/// Bring label names/roles in line with the project settings.
pub fn apply_roles_from_project(st: &mut ImageState, p: &Project) {
    if p.image.mode == ImageMode::Threshold && !st.edited && p.image.labels_path.is_none() {
        let s = image2d::make_labels(&st.rgb, &p.image);
        st.labels = s;
        st.dirty_tex = true;
        return;
    }
    for (i, c) in p.image.colors.iter().enumerate() {
        if i < st.labels.n_labels() && st.labels.colors[i] == c.color {
            st.labels.names[i] = c.name.clone();
            st.labels.roles[i] = c.role;
        }
    }
    if p.image.mode == ImageMode::Threshold && st.labels.n_labels() == 2 && st.labels.names[0] == "object" {
        st.labels.roles[0] = p.image.object_role;
        st.labels.roles[1] = p.image.background_role;
    }
}

pub fn rebuild_geometry(st: &mut ImageState, p: &Project) {
    let pixel = p.image.width / st.labels.width.max(1) as f64;
    match image2d::planar_geometry(&st.labels, pixel, p.image.simplify_px, p.physics.flow_direction.inlet_side()) {
        Ok(mut g) => {
            image2d::apply_patch_rules(&mut g, &p.patches.rules);
            st.geom = Some(g);
            st.geom_err = None;
        }
        Err(e) => {
            st.geom = None;
            st.geom_err = Some(format!("{e:#}"));
        }
    }
    st.dirty_tex = true;
}

fn label_color(l: &Labels, i: u16) -> Color32 {
    let c = l.colors.get(i as usize).copied().unwrap_or([0, 0, 0]);
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Overlay colour that shows the role of a region.
fn role_tint(role: RegionRole, base: [u8; 3]) -> [u8; 4] {
    match role {
        RegionRole::Fluid => [60, 150, 255, 255],
        RegionRole::Solid => [255, 150, 60, 255],
        RegionRole::Ignore => [base[0] / 3, base[1] / 3, base[2] / 3, 60],
    }
}

fn upload_textures(ctx: &egui::Context, st: &mut ImageState) {
    let (w, h) = (st.rgb.width() as usize, st.rgb.height() as usize);
    if st.tex_img.is_none() {
        let rgba: Vec<u8> = st.rgb.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2], 255]).collect();
        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
        st.tex_img = Some(ctx.load_texture("fcm-image", img, egui::TextureOptions::NEAREST));
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for &l in &st.labels.data {
        let role = st.labels.roles.get(l as usize).copied().unwrap_or(RegionRole::Ignore);
        let t = role_tint(role, st.labels.colors.get(l as usize).copied().unwrap_or([0; 3]));
        let a = if l == st.sel_label { 255 } else { t[3] };
        rgba.extend_from_slice(&[t[0], t[1], t[2], a]);
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
    match &mut st.tex_lab {
        Some(t) => t.set(img, egui::TextureOptions::NEAREST),
        None => st.tex_lab = Some(ctx.load_texture("fcm-labels", img, egui::TextureOptions::NEAREST)),
    }
    st.dirty_tex = false;
}

/// The image view in the central panel.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.lang;
    let de = lang == Lang::De;
    let ctx = ui.ctx().clone();
    let Some(st) = &mut app.image else { return };
    if st.dirty_tex {
        upload_textures(&ctx, st);
    }
    // toolbar
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tool, Tool::Select, if de { "👆 Bereich wählen" } else { "👆 Pick region" });
        ui.selectable_value(&mut st.tool, Tool::Brush, if de { "🖌 Malen" } else { "🖌 Paint" });
        ui.selectable_value(&mut st.tool, Tool::Polygon, "⬠ Polygon");
        ui.selectable_value(&mut st.tool, Tool::Boundary, if de { "📏 Rand benennen" } else { "📏 Name boundary" });
        ui.separator();
        if st.tool == Tool::Brush {
            ui.add(egui::Slider::new(&mut st.brush, 1.0..=80.0).text("px"));
        }
        ui.label(if de { "Überlagerung" } else { "Overlay" });
        ui.add(egui::Slider::new(&mut st.overlay, 0.0..=1.0).show_value(false));
        if ui.button(if de { "⛶ Einpassen" } else { "⛶ Fit" }).clicked() {
            st.zoom = 1.0;
            st.pan = egui::Vec2::ZERO;
        }
    });
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(24, 26, 32));
    let (w, h) = (st.rgb.width() as f32, st.rgb.height() as f32);
    let fit = (rect.width() / w).min(rect.height() / h) * 0.95;
    let scale = fit * st.zoom;
    let origin = rect.center() - egui::vec2(w, h) * scale * 0.5 + st.pan;
    let to_screen = |px: f32, py: f32| Pos2::new(origin.x + px * scale, origin.y + py * scale);
    let to_px = |p: Pos2| ((p.x - origin.x) / scale, (p.y - origin.y) / scale);
    let img_rect = egui::Rect::from_min_size(origin, egui::vec2(w, h) * scale);
    let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    if let Some(t) = &st.tex_img {
        painter.image(t.id(), img_rect, uv, Color32::WHITE);
    }
    if let Some(t) = &st.tex_lab {
        painter.image(t.id(), img_rect, uv, Color32::from_white_alpha((st.overlay * 255.0) as u8));
    }
    // zoom & pan
    if resp.hovered() {
        let s = ui.input(|i| i.smooth_scroll_delta.y);
        if s != 0.0 {
            let f = (s * 0.002).exp();
            if let Some(mp) = resp.hover_pos() {
                st.pan = (st.pan - (mp - rect.center())) * f + (mp - rect.center());
            }
            st.zoom = (st.zoom * f).clamp(0.1, 60.0);
        }
    }
    if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
        st.pan += resp.drag_delta();
    }
    // boundary chains
    let pixel = app.project.image.width / st.labels.width.max(1) as f64;
    let hpx = st.labels.height as f64;
    if let Some(g) = &st.geom {
        for (ci, c) in g.chains.iter().enumerate() {
            if c.patch == u32::MAX {
                continue;
            }
            let col = {
                let k = crate::viewer::palette(c.patch as usize + 1);
                Color32::from_rgb((k[0] * 255.0) as u8, (k[1] * 255.0) as u8, (k[2] * 255.0) as u8)
            };
            let pts: Vec<Pos2> = c.points.iter().map(|q| to_screen((q[0] / pixel) as f32, (hpx - q[1] / pixel) as f32)).collect();
            let width = if st.sel_chain == Some(ci) { 4.0 } else { 2.0 };
            painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(width, col)));
            if let Some(mid) = pts.get(pts.len() / 2) {
                if st.zoom > 0.6 || pts.len() > 6 {
                    let name = &g.patches[c.patch as usize].name;
                    painter.text(*mid + egui::vec2(4.0, -4.0), egui::Align2::LEFT_BOTTOM, name, egui::FontId::proportional(12.0), col);
                }
            }
        }
    }
    // polygon in progress
    if !st.poly.is_empty() {
        let pts: Vec<Pos2> = st.poly.iter().map(|p| to_screen(p.x, p.y)).collect();
        painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(2.0, Color32::YELLOW)));
        for p in pts {
            painter.circle_filled(p, 3.0, Color32::YELLOW);
        }
    }
    if let Some(mp) = resp.hover_pos() {
        if st.tool == Tool::Brush {
            painter.circle_stroke(mp, st.brush * scale, egui::Stroke::new(1.0, Color32::WHITE));
        }
    }
    let mut changed_labels = false;
    let mut changed_rules: Option<[f64; 3]> = None;
    match st.tool {
        Tool::Select => {
            if resp.clicked() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let (x, y) = to_px(p);
                    let l = st.labels.at(x as i64, y as i64);
                    if l != OUTSIDE {
                        st.sel_label = l;
                        st.dirty_tex = true;
                    }
                }
            }
        }
        Tool::Brush => {
            if resp.dragged_by(egui::PointerButton::Primary) || resp.clicked() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let (cx, cy) = to_px(p);
                    let r = st.brush;
                    let (wl, hl) = (st.labels.width as i64, st.labels.height as i64);
                    for y in (cy - r) as i64..=(cy + r) as i64 {
                        for x in (cx - r) as i64..=(cx + r) as i64 {
                            if x < 0 || y < 0 || x >= wl || y >= hl {
                                continue;
                            }
                            if ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)) <= r * r {
                                st.labels.data[y as usize * wl as usize + x as usize] = st.sel_label;
                            }
                        }
                    }
                    st.edited = true;
                    st.dirty_tex = true;
                }
            }
            if resp.drag_stopped() || resp.clicked() {
                changed_labels = true;
            }
        }
        Tool::Polygon => {
            if resp.double_clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if st.poly.len() >= 3 {
                    fill_polygon(&mut st.labels, &st.poly, st.sel_label);
                    st.edited = true;
                    changed_labels = true;
                }
                st.poly.clear();
            } else if resp.clicked() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let (x, y) = to_px(p);
                    st.poly.push(Pos2::new(x, y));
                }
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                st.poly.clear();
            }
        }
        Tool::Boundary => {
            if resp.clicked() {
                if let (Some(p), Some(g)) = (resp.interact_pointer_pos(), &st.geom) {
                    let (x, y) = to_px(p);
                    let q = [x as f64 * pixel, (hpx - y as f64) * pixel, 0.0];
                    st.sel_chain = nearest_chain(g, q);
                    if st.sel_chain.is_some() {
                        changed_rules = Some(q);
                    }
                }
            }
        }
    }
    // hint line
    let msg = match st.tool {
        Tool::Select => if de { "Klick wählt einen Bereich; Rolle und Name links festlegen. Rechte Maustaste: verschieben, Mausrad: zoomen." } else { "Click selects a region; set its role and name on the left. Right drag: pan, wheel: zoom." },
        Tool::Brush => if de { "Mit dem gewählten Bereich übermalen (korrigiert die Erkennung)." } else { "Paint with the selected region (corrects the detection)." },
        Tool::Polygon => if de { "Punkte klicken, Doppelklick oder Enter füllt mit dem gewählten Bereich, Esc bricht ab." } else { "Click points, double click or Enter fills with the selected region, Esc cancels." },
        Tool::Boundary => if de { "Einen Rand anklicken und links als Einlass, Auslass, Wand ... benennen." } else { "Click a boundary and name it on the left as inlet, outlet, wall ..." },
    };
    painter.text(rect.left_top() + egui::vec2(8.0, 8.0), egui::Align2::LEFT_TOP, msg, egui::FontId::proportional(13.0), Color32::from_gray(220));
    if let Some(e) = &st.geom_err {
        painter.text(rect.left_bottom() + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, e, egui::FontId::proportional(13.0), Color32::from_rgb(240, 120, 100));
    }
    let _ = changed_rules;
    if changed_labels {
        let p = app.project.clone();
        if let Some(st) = &mut app.image {
            image2d::merge_small_regions(&mut st.labels, 0);
            rebuild_geometry(st, &p);
        }
    }
}

fn nearest_chain(g: &image2d::PlanarGeometry, q: [f64; 3]) -> Option<usize> {
    let mut best = None;
    let mut bd = f64::INFINITY;
    for (i, c) in g.chains.iter().enumerate() {
        if c.patch == u32::MAX {
            continue;
        }
        for w in c.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 { (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let d = ((a[0] + t * dx - q[0]).powi(2) + (a[1] + t * dy - q[1]).powi(2)).sqrt();
            if d < bd {
                bd = d;
                best = Some(i);
            }
        }
    }
    best
}

fn fill_polygon(l: &mut Labels, poly: &[Pos2], label: u16) {
    let pts: Vec<[f64; 2]> = poly.iter().map(|p| [p.x as f64, p.y as f64]).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in &pts {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    for y in (y0.max(0.0) as usize)..=(y1.min(l.height as f64 - 1.0) as usize) {
        for x in (x0.max(0.0) as usize)..=(x1.min(l.width as f64 - 1.0) as usize) {
            if image2d::point_in_polygon([x as f64 + 0.5, y as f64 + 0.5], &pts) {
                l.data[y * l.width + x] = label;
            }
        }
    }
}

/// Region and boundary lists in the wizard (step 3 for images).
pub fn side_panel(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.lang;
    let de = lang == Lang::De;
    ui.label(RichText::new(if de { "❓ Welche Bereiche sollen vernetzt werden?" } else { "❓ Which regions should be meshed?" }).strong());
    ui.label(
        RichText::new(if de {
            "Blau = Fluid, Orange = Festkörper, dunkel = nicht vernetzt. Für eine Umströmung ist das Objekt meist ein Loch."
        } else {
            "Blue = fluid, orange = solid, dark = not meshed. For a flow around an object the object is usually a hole."
        })
        .weak(),
    );
    let mut changed = false;
    let mut add_region = false;
    if let Some(st) = &mut app.image {
        let counts = st.labels.pixel_counts();
        egui::Grid::new("regions").num_columns(4).striped(true).show(ui, |ui| {
            for i in 0..st.labels.n_labels() {
                let sel = st.sel_label as usize == i;
                if ui.radio(sel, RichText::new("■").color(label_color(&st.labels, i as u16))).clicked() {
                    st.sel_label = i as u16;
                    st.dirty_tex = true;
                }
                if ui.add_sized([100.0, 20.0], egui::TextEdit::singleline(&mut st.labels.names[i])).lost_focus() {
                    changed = true;
                }
                let mut r = st.labels.roles[i];
                egui::ComboBox::from_id_salt(format!("role{i}"))
                    .selected_text(role_name(lang, r))
                    .width(100.0)
                    .show_ui(ui, |ui| {
                        for rr in [RegionRole::Fluid, RegionRole::Solid, RegionRole::Ignore] {
                            ui.selectable_value(&mut r, rr, role_name(lang, rr));
                        }
                    });
                if r != st.labels.roles[i] {
                    st.labels.roles[i] = r;
                    changed = true;
                }
                ui.label(RichText::new(format!("{} px", counts.get(i).copied().unwrap_or(0))).weak().small());
                ui.end_row();
            }
        });
        if ui.button(if de { "+ Neuer Bereich (zum Malen)" } else { "+ New region (to paint)" }).clicked() {
            add_region = true;
        }
        if add_region {
            let n = st.labels.n_labels();
            let c = crate::viewer::palette(n + 2);
            st.labels.colors.push([(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8]);
            st.labels.names.push(format!("region_{}", n + 1));
            st.labels.roles.push(RegionRole::Solid);
            st.sel_label = n as u16;
            st.tool = Tool::Brush;
            st.edited = true;
            changed = true;
        }
    }
    if changed {
        // keep the project in sync so the engine sees the same roles
        if let Some(st) = &app.image {
            app.project.image.colors = color_roles(&st.labels);
            if app.project.image.mode == ImageMode::Threshold && st.labels.n_labels() >= 2 {
                app.project.image.object_role = st.labels.roles[0];
                app.project.image.background_role = st.labels.roles[1];
            }
            if st.labels.n_labels() > 2 {
                // more than object/background: store as label image
                app.project.image.mode = ImageMode::ColorRegions;
            }
        }
        let p = app.project.clone();
        if let Some(st) = &mut app.image {
            rebuild_geometry(st, &p);
        }
    }
    ui.separator();
    ui.label(RichText::new(if de { "❓ Welche Ränder sind Einlass, Auslass, Wand?" } else { "❓ Which boundaries are inlet, outlet, wall?" }).strong());
    let Some(st) = &app.image else { return };
    let Some(g) = st.geom.clone() else {
        if let Some(e) = &st.geom_err {
            ui.colored_label(Color32::from_rgb(240, 120, 100), e);
        }
        return;
    };
    let sel_chain = st.sel_chain;
    let mut rename: Option<(usize, String, PatchKind)> = None;
    egui::Grid::new("bpatches").num_columns(3).striped(true).show(ui, |ui| {
        for (i, p) in g.patches.iter().enumerate() {
            let used = g.chains.iter().any(|c| c.patch == i as u32);
            if !used {
                continue;
            }
            let k = crate::viewer::palette(i + 1);
            ui.label(RichText::new("■").color(Color32::from_rgb((k[0] * 255.0) as u8, (k[1] * 255.0) as u8, (k[2] * 255.0) as u8)));
            let mut name = p.name.clone();
            let r = ui.add_sized([110.0, 20.0], egui::TextEdit::singleline(&mut name));
            let mut kind = p.kind;
            egui::ComboBox::from_id_salt(format!("bk{i}")).selected_text(kind_label(lang, kind)).width(90.0).show_ui(ui, |ui| {
                for kk in PatchKind::ALL {
                    ui.selectable_value(&mut kind, kk, kind_label(lang, kk));
                }
            });
            if (r.lost_focus() && name != p.name) || kind != p.kind {
                rename = Some((i, name, kind));
            }
            ui.end_row();
        }
    });
    if let Some((i, name, kind)) = rename {
        // rename/retype every chain of this patch via a group rule
        let old = g.patches[i].name.clone();
        app.project.patches.rules.retain(|r| !(r.name == name && matches!(r.select, Selector::Group { .. })));
        app.project.patches.rules.push(PatchRule { name: name.clone(), kind, select: Selector::Group { name: old } });
        let p = app.project.clone();
        if let Some(st) = &mut app.image {
            rebuild_geometry(st, &p);
        }
    }
    if let Some(ci) = sel_chain {
        if let Some(c) = g.chains.get(ci) {
            ui.separator();
            ui.label(RichText::new(if de { "Gewählter Rand" } else { "Selected boundary" }).strong());
            let current = g.patches.get(c.patch as usize).map(|p| p.name.clone()).unwrap_or_default();
            ui.label(format!("{}: {current}", if de { "jetzt" } else { "now" }));
            ui.horizontal_wrapped(|ui| {
                for (name, kind) in [
                    ("inlet", PatchKind::Inlet),
                    ("outlet", PatchKind::Outlet),
                    ("wall", PatchKind::Wall),
                    ("symmetry", PatchKind::Symmetry),
                    ("farfield", PatchKind::Farfield),
                ] {
                    if ui.button(kind_label(lang, kind)).clicked() {
                        let mid = c.points[c.points.len() / 2];
                        app.project.patches.rules.push(PatchRule {
                            name: name.to_string(),
                            kind,
                            select: Selector::Seeds { points: vec![[mid[0], mid[1], 0.0]] },
                        });
                        let p = app.project.clone();
                        if let Some(st) = &mut app.image {
                            rebuild_geometry(st, &p);
                        }
                    }
                }
            });
        }
    }
}

fn role_name(l: Lang, r: RegionRole) -> &'static str {
    match (l, r) {
        (Lang::De, RegionRole::Fluid) => "Fluid",
        (Lang::De, RegionRole::Solid) => "Festkörper",
        (Lang::De, RegionRole::Ignore) => "nicht vernetzen",
        (_, RegionRole::Fluid) => "fluid",
        (_, RegionRole::Solid) => "solid",
        (_, RegionRole::Ignore) => "not meshed",
    }
}

fn kind_label(l: Lang, k: PatchKind) -> &'static str {
    match (l, k) {
        (Lang::De, PatchKind::Wall) => "Wand",
        (Lang::De, PatchKind::Inlet) => "Einlass",
        (Lang::De, PatchKind::Outlet) => "Auslass",
        (Lang::De, PatchKind::Symmetry) => "Symmetrie",
        (Lang::De, PatchKind::Farfield) => "Fernfeld",
        (Lang::De, PatchKind::Interface) => "Interface",
        (Lang::De, PatchKind::Empty) => "leer",
        (Lang::De, PatchKind::Patch) => "Patch",
        (_, k) => k.as_str(),
    }
}
