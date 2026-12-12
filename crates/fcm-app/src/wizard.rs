//! Wizard steps, expert panel and log.

use crate::{viewer, App, Lang, LogKind, Step};
use eframe::egui::{self, RichText};
use fcm_core::intent;
use fcm_core::patches::first_cell_height;
use fcm_core::project::*;
use glam::{DVec3, Vec3};

fn heading(ui: &mut egui::Ui, s: &str) {
    ui.label(RichText::new(s).strong().size(16.0));
}

fn hint(ui: &mut egui::Ui, s: &str) {
    ui.label(RichText::new(s).weak().italics());
}

fn question(ui: &mut egui::Ui, s: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(format!("❓ {s}")).strong());
}

/// Engineering formatting for lengths.
pub fn fmt_len(v: f64) -> String {
    let a = v.abs();
    if a == 0.0 {
        "0".into()
    } else if a >= 1.0 {
        format!("{v:.3} m")
    } else if a >= 1e-3 {
        format!("{:.3} mm", v * 1e3)
    } else {
        format!("{:.2} µm", v * 1e6)
    }
}

fn len_drag(ui: &mut egui::Ui, v: &mut f64, reference: f64) -> egui::Response {
    let speed = (reference.abs().max(1e-9)) * 0.005;
    ui.add(egui::DragValue::new(v).speed(speed).range(0.0..=f64::MAX).custom_formatter(|x, _| if x == 0.0 { "auto".into() } else { fmt_len(x) }))
}

fn kind_name(l: Lang, k: PatchKind) -> &'static str {
    let (en, de) = match k {
        PatchKind::Wall => ("wall", "Wand"),
        PatchKind::Inlet => ("inlet", "Einlass"),
        PatchKind::Outlet => ("outlet", "Auslass"),
        PatchKind::Symmetry => ("symmetry", "Symmetrie"),
        PatchKind::Farfield => ("far field", "Fernfeld"),
        PatchKind::Patch => ("patch", "Patch"),
        PatchKind::Interface => ("interface", "Interface"),
        PatchKind::Empty => ("empty (2D)", "leer (2D)"),
    };
    if l == Lang::De {
        de
    } else {
        en
    }
}

fn side_name(l: Lang, s: Side, planar: bool) -> &'static str {
    let (en, de) = match s {
        Side::XMin => ("left (x min)", "links (x min)"),
        Side::XMax => ("right (x max)", "rechts (x max)"),
        Side::YMin if planar => ("bottom (y min)", "unten (y min)"),
        Side::YMax if planar => ("top (y max)", "oben (y max)"),
        Side::YMin => ("front (y min)", "vorne (y min)"),
        Side::YMax => ("back (y max)", "hinten (y max)"),
        Side::ZMin => ("bottom (z min)", "unten (z min)"),
        Side::ZMax => ("top (z max)", "oben (z max)"),
    };
    if l == Lang::De {
        de
    } else {
        en
    }
}

// ---------------------------------------------------------------------------

pub fn left_panel(app: &mut App, ui: &mut egui::Ui) {
    // step list
    ui.add_space(4.0);
    let current = app.step;
    egui::Grid::new("steps").num_columns(2).spacing([6.0, 2.0]).show(ui, |ui| {
        for (i, s) in Step::ALL.iter().enumerate() {
            let skip = (*s == Step::Check || *s == Step::Regions) && app.project.input.kind == InputKind::Cad && *s == Step::Check;
            let label = format!("{}  {}", i + 1, s.title(app.lang));
            let text = if *s == current { RichText::new(label).strong().color(egui::Color32::from_rgb(120, 180, 255)) } else { RichText::new(label) };
            if ui.add_enabled(!skip, egui::Button::selectable(*s == current, text)).clicked() {
                app.step = *s;
                app.need_input_upload = true;
            }
            if i % 2 == 1 {
                ui.end_row();
            }
        }
    });
    ui.separator();
    explain_box(app, ui);
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        match app.step {
            Step::Geometry => step_geometry(app, ui),
            Step::Check => step_check(app, ui),
            Step::Regions => step_regions(app, ui),
            Step::Physics => step_physics(app, ui, false),
            Step::Mesh => step_mesh(app, ui, false),
            Step::Export => step_export(app, ui),
            Step::Run => step_run(app, ui),
            Step::Quality => step_quality(app, ui),
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let i = Step::ALL.iter().position(|s| *s == app.step).unwrap_or(0);
            if i > 0 && ui.button(format!("◀ {}", app.lang.t("Back", "Zurück"))).clicked() {
                app.step = Step::ALL[i - 1];
                app.need_input_upload = true;
            }
            if i + 1 < Step::ALL.len() && app.step != Step::Run {
                let next = if app.step == Step::Export { app.lang.t("Generate mesh ▶", "Vernetzen ▶") } else { app.lang.t("Next ▶", "Weiter ▶") };
                if ui.button(RichText::new(next).strong()).clicked() {
                    if app.step == Step::Export {
                        let ctx = ui.ctx().clone();
                        app.start_meshing(&ctx);
                    } else {
                        app.step = Step::ALL[i + 1];
                        app.need_input_upload = true;
                    }
                }
            }
        });
    });
}

fn explain_box(app: &mut App, ui: &mut egui::Ui) {
    let title = app.lang.t("💬 Describe your case in words", "💬 Beschreibe dein Setup in Worten");
    egui::CollapsingHeader::new(title).default_open(app.step == Step::Geometry).show(ui, |ui| {
        hint(
            ui,
            app.lang.t(
                "e.g. \"External flow around the wing at 20 m/s, inlet left, y+ 1, refine the trailing edge, export OpenFOAM\"",
                "z.B. \"Umströmung des Flügels mit 20 m/s, Einlass links, y+ 1, feiner an der Hinterkante, Export OpenFOAM\"",
            ),
        );
        ui.add(egui::TextEdit::multiline(&mut app.describe).desired_rows(3).desired_width(f32::INFINITY));
        ui.horizontal(|ui| {
            if ui.button(app.lang.t("Suggest settings", "Einstellungen vorschlagen")).clicked() {
                let ctx = app.intent_context();
                app.suggestions = intent::suggest(&app.describe, &ctx).into_iter().map(|s| (s, true)).collect();
                if app.suggestions.is_empty() {
                    app.warn(app.lang.t("Nothing recognised; try words like inlet, outlet, wall, y+, m/s, external, internal.", "Nichts erkannt; versuche Begriffe wie Einlass, Auslass, Wand, y+, m/s, außen, innen.").to_string());
                }
            }
            ui.label(RichText::new(app.lang.t("rule-based, offline", "regelbasiert, offline")).weak().small());
        });
        if !app.suggestions.is_empty() {
            let lang = app.lang;
            for (s, on) in app.suggestions.iter_mut() {
                let text = if lang == Lang::De { &s.de } else { &s.en };
                ui.checkbox(on, text.as_str()).on_hover_text(&s.source);
            }
            ui.horizontal(|ui| {
                if ui.button(RichText::new(app.lang.t("Apply selected", "Auswahl übernehmen")).strong()).clicked() {
                    app.apply_suggestions();
                }
                if ui.button(app.lang.t("Discard", "Verwerfen")).clicked() {
                    app.suggestions.clear();
                }
            });
        }
    });
}

fn step_geometry(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, app.lang.t("1 · Geometry", "1 · Geometrie"));
    hint(
        ui,
        app.lang.t(
            "Triangle surfaces (STL, OBJ, PLY, 3MF), CAD (STEP, IGES) or an image (PNG, JPG, TIFF, BMP) for planar meshes.",
            "Dreiecksflächen (STL, OBJ, PLY, 3MF), CAD (STEP, IGES) oder ein Bild (PNG, JPG, TIFF, BMP) für 2D-Netze.",
        ),
    );
    if ui.button(RichText::new(app.lang.t("📂 Open file...", "📂 Datei öffnen...")).strong()).clicked() {
        if let Some(p) = rfd::FileDialog::new()
            .add_filter("Geometry", &["stl", "obj", "ply", "3mf", "step", "stp", "iges", "igs", "brep", "png", "jpg", "jpeg", "bmp", "tif", "tiff"])
            .add_filter(app.lang.t("Project", "Projekt"), &["toml"])
            .pick_file()
        {
            app.open_any(&p);
        }
    }
    if app.project.input.path.is_empty() {
        return;
    }
    ui.label(format!("{}: {}", app.lang.t("File", "Datei"), app.project.input.path));
    match app.project.input.kind {
        InputKind::Surface => {
            question(ui, app.lang.t("In which unit was the model drawn?", "In welcher Einheit wurde das Modell gezeichnet?"));
            let mut s = app.project.input.scale;
            ui.horizontal(|ui| {
                for (label, v) in [("m", 1.0), ("cm", 0.01), ("mm", 0.001), ("inch", 0.0254)] {
                    ui.radio_value(&mut s, v, label);
                }
            });
            if s != app.project.input.scale {
                app.project.input.scale = s;
                app.reload_input();
            }
            if let Some(su) = &app.surface {
                let r = &su.report;
                let ext = DVec3::from(r.bbox_max) - DVec3::from(r.bbox_min);
                egui::Grid::new("geominfo").num_columns(2).show(ui, |ui| {
                    ui.label(app.lang.t("Triangles", "Dreiecke"));
                    ui.label(format!("{}", r.triangles));
                    ui.end_row();
                    ui.label(app.lang.t("Size", "Abmessungen"));
                    ui.label(format!("{} × {} × {}", fmt_len(ext.x), fmt_len(ext.y), fmt_len(ext.z)));
                    ui.end_row();
                    ui.label(app.lang.t("Closed", "Geschlossen"));
                    ui.label(if r.watertight() { app.lang.t("yes", "ja") } else { app.lang.t("no – see step 2", "nein – siehe Schritt 2") });
                    ui.end_row();
                });
            }
        }
        InputKind::Cad => {
            hint(ui, app.lang.t("STEP/IGES units are converted to metres automatically.", "STEP/IGES-Einheiten werden automatisch in Meter umgerechnet."));
        }
        InputKind::Image => {
            question(ui, app.lang.t("How wide is the whole image in reality?", "Wie breit ist das ganze Bild in Wirklichkeit?"));
            let mut w = app.project.image.width;
            ui.horizontal(|ui| {
                len_drag(ui, &mut w, 1.0);
                ui.label(app.lang.t("(sets the scale)", "(legt den Maßstab fest)"));
            });
            if w != app.project.image.width && w > 0.0 {
                app.project.image.width = w;
                app.after_settings_change();
            }
            question(ui, app.lang.t("What does the image show?", "Was zeigt das Bild?"));
            let mut mode = app.project.image.mode;
            ui.radio_value(&mut mode, ImageMode::Threshold, app.lang.t("A dark shape on a light background (photo, silhouette, drawing)", "Eine dunkle Form auf hellem Hintergrund (Foto, Silhouette, Zeichnung)"));
            ui.radio_value(&mut mode, ImageMode::ColorRegions, app.lang.t("Colour-coded regions (every colour is a material or region)", "Farbcodierte Bereiche (jede Farbe ist ein Material oder Bereich)"));
            if mode != app.project.image.mode {
                app.project.image.mode = mode;
                app.project.image.labels_path = None;
                app.reload_input();
            }
        }
    }
}

fn step_check(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, app.lang.t("2 · Check & repair", "2 · Prüfen & reparieren"));
    if app.project.input.kind != InputKind::Surface {
        hint(ui, app.lang.t("Only triangle surfaces need checking.", "Nur Dreiecksflächen müssen geprüft werden."));
        return;
    }
    let Some(s) = &app.surface else { return };
    let (a, b) = (s.report_raw.clone(), s.report.clone());
    let log = s.repair_log.clone();
    egui::Grid::new("check").striped(true).num_columns(3).show(ui, |ui| {
        ui.label("");
        ui.label(RichText::new(app.lang.t("as loaded", "geladen")).strong());
        ui.label(RichText::new(app.lang.t("after repair", "nach Reparatur")).strong());
        ui.end_row();
        let rows: [(&str, &str, usize, usize); 6] = [
            ("Open edges", "Offene Kanten", a.boundary_edges, b.boundary_edges),
            ("Holes", "Löcher", a.holes, b.holes),
            ("Non-manifold edges", "Nicht-mannigfaltige Kanten", a.nonmanifold_edges, b.nonmanifold_edges),
            ("Flipped normals", "Falsche Normalen", a.inconsistent_edges, b.inconsistent_edges),
            ("Degenerate triangles", "Entartete Dreiecke", a.degenerate, b.degenerate),
            ("Duplicate triangles", "Doppelte Dreiecke", a.duplicates, b.duplicates),
        ];
        for (en, de, x, y) in rows {
            ui.label(app.lang.t(en, de));
            let col = |v: usize| if v == 0 { egui::Color32::from_rgb(120, 200, 120) } else { egui::Color32::from_rgb(240, 130, 90) };
            ui.label(RichText::new(x.to_string()).color(col(x)));
            ui.label(RichText::new(y.to_string()).color(col(y)));
            ui.end_row();
        }
        ui.label(app.lang.t("Volume", "Volumen"));
        ui.label(format!("{:.4e}", a.volume));
        ui.label(format!("{:.4e}", b.volume));
        ui.end_row();
    });
    if a.volume < 0.0 && b.volume > 0.0 {
        hint(ui, app.lang.t("Normals pointed inward and were flipped.", "Die Normalen zeigten nach innen und wurden umgedreht."));
    }
    if let Some(l) = log {
        hint(
            ui,
            &format!(
                "{}: {} / {} / {} / {} / {}",
                app.lang.t("Repair: welded, degenerate, duplicates, holes filled, flipped", "Reparatur: verschweißt, entartet, doppelt, Löcher gefüllt, gedreht"),
                l.welded_vertices,
                l.removed_degenerate,
                l.removed_duplicates,
                l.filled_holes,
                l.flipped_triangles
            ),
        );
    }
    ui.label(RichText::new(app.lang.t("Red lines in the view: open edges · yellow: non-manifold", "Rote Linien in der Ansicht: offene Kanten · gelb: nicht-mannigfaltig")).small());
    question(ui, app.lang.t("Repair the surface automatically?", "Oberfläche automatisch reparieren?"));
    let mut changed = false;
    changed |= ui.checkbox(&mut app.project.repair_enabled, app.lang.t("Repair before meshing", "Vor dem Vernetzen reparieren")).changed();
    ui.add_enabled_ui(app.project.repair_enabled, |ui| {
        changed |= ui.checkbox(&mut app.project.repair.orient_outward, app.lang.t("Orient normals outward", "Normalen nach außen ausrichten")).changed();
        changed |= ui.checkbox(&mut app.project.repair.remove_degenerate, app.lang.t("Remove degenerate triangles", "Entartete Dreiecke entfernen")).changed();
        changed |= ui.checkbox(&mut app.project.repair.remove_duplicates, app.lang.t("Remove duplicates", "Doppelte entfernen")).changed();
        ui.horizontal(|ui| {
            ui.label(app.lang.t("Fill holes up to", "Löcher füllen bis"));
            changed |= ui.add(egui::DragValue::new(&mut app.project.repair.fill_holes_max_edges).range(0..=100_000)).changed();
            ui.label(app.lang.t("edges", "Kanten"));
        });
        ui.horizontal(|ui| {
            ui.label(app.lang.t("Weld tolerance (relative)", "Verschweiß-Toleranz (relativ)"));
            changed |= ui.add(egui::DragValue::new(&mut app.project.repair.weld_tolerance_rel).speed(1e-8).range(0.0..=1e-2)).changed();
        });
    });
    if changed {
        app.refresh_surface(true);
        app.step = Step::Check;
    }
    if b.nonmanifold_edges > 0 || b.boundary_edges > 0 {
        ui.colored_label(
            egui::Color32::from_rgb(240, 150, 90),
            app.lang.t(
                "The surface is still not closed. A shell mesh works, a volume mesh will probably fail. Large holes need fixing in the CAD tool.",
                "Die Oberfläche ist noch nicht geschlossen. Ein Schalennetz geht, ein Volumennetz wird vermutlich scheitern. Große Löcher im CAD-Programm schließen.",
            ),
        );
    }
}

fn step_regions(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, app.lang.t("3 · Regions & patches", "3 · Bereiche & Patches"));
    if app.image.is_some() {
        crate::imgedit::side_panel(app, ui);
        return;
    }
    if app.project.input.kind == InputKind::Cad {
        hint(ui, app.lang.t("CAD faces become patches. Use side rules below or describe them in words.", "CAD-Flächen werden zu Patches. Seitenregeln unten verwenden oder in Worten beschreiben."));
        side_rules(app, ui, false);
        return;
    }
    if app.surface.is_none() {
        return;
    }
    hint(
        ui,
        app.lang.t(
            "The surface is split into smooth segments at sharp edges. Every segment belongs to a patch (boundary condition). Pick a patch below, then click segments in the 3D view.",
            "Die Oberfläche wird an scharfen Kanten in glatte Segmente geteilt. Jedes Segment gehört zu einem Patch (Randbedingung). Unten einen Patch wählen, dann Segmente in der 3D-Ansicht anklicken.",
        ),
    );
    ui.horizontal(|ui| {
        ui.label(app.lang.t("Feature angle", "Kantenwinkel"));
        if ui.add(egui::Slider::new(&mut app.project.patches.feature_angle_deg, 5.0..=90.0).suffix("°")).changed() {
            app.refresh_surface(false);
        }
    });
    let n_seg = app.surface.as_ref().map(|s| s.patched.segment_info.len()).unwrap_or(0);
    ui.label(format!("{n_seg} {}", app.lang.t("segments", "Segmente")));

    question(ui, app.lang.t("Which patches does your case have?", "Welche Patches hat dein Fall?"));
    let lang = app.lang;
    let patches = app.surface.as_ref().map(|s| s.patched.patches.clone()).unwrap_or_default();
    let mut counts = vec![0usize; patches.len()];
    if let Some(s) = &app.surface {
        for &p in &s.patched.triangle_patch {
            counts[p as usize] += 1;
        }
    }
    let mut rename: Option<(String, String)> = None;
    let mut rekind: Option<(String, PatchKind)> = None;
    let mut remove: Option<String> = None;
    egui::Grid::new("patches").num_columns(4).striped(true).show(ui, |ui| {
        for (i, p) in patches.iter().enumerate() {
            let c = viewer::palette(i);
            let col = egui::Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
            let active = app.active_patch == p.name;
            if ui.radio(active, RichText::new("■").color(col)).clicked() {
                app.active_patch = p.name.clone();
            }
            let mut name = p.name.clone();
            if ui.add_sized([110.0, 20.0], egui::TextEdit::singleline(&mut name)).lost_focus() && name != p.name && !name.is_empty() {
                rename = Some((p.name.clone(), name));
            }
            let mut k = p.kind;
            egui::ComboBox::from_id_salt(format!("kind{i}")).selected_text(kind_name(lang, k)).width(90.0).show_ui(ui, |ui| {
                for kk in PatchKind::ALL {
                    ui.selectable_value(&mut k, kk, kind_name(lang, kk));
                }
            });
            if k != p.kind {
                rekind = Some((p.name.clone(), k));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}", counts[i])).weak().small());
                if p.name != app.project.patches.default_name && ui.small_button("✖").clicked() {
                    remove = Some(p.name.clone());
                }
            });
            ui.end_row();
        }
    });
    if let Some((old, new)) = rename {
        if old == app.project.patches.default_name {
            app.project.patches.default_name = new.clone();
        }
        for r in &mut app.project.patches.rules {
            if r.name == old {
                r.name = new.clone();
            }
        }
        if app.active_patch == old {
            app.active_patch = new;
        }
        app.refresh_surface(false);
    }
    if let Some((name, k)) = rekind {
        if name == app.project.patches.default_name {
            app.project.patches.default_kind = k;
        }
        for r in &mut app.project.patches.rules {
            if r.name == name {
                r.kind = k;
            }
        }
        app.refresh_surface(false);
    }
    if let Some(name) = remove {
        app.project.patches.rules.retain(|r| r.name != name);
        app.refresh_surface(false);
    }
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut app.new_patch_name).hint_text(app.lang.t("new patch name", "neuer Patch-Name")).desired_width(130.0));
        let mut k = app.new_patch_kind;
        egui::ComboBox::from_id_salt("newkind").selected_text(kind_name(lang, k)).width(90.0).show_ui(ui, |ui| {
            for kk in PatchKind::ALL {
                ui.selectable_value(&mut k, kk, kind_name(lang, kk));
            }
        });
        app.new_patch_kind = k;
        if ui.button(app.lang.t("+ Add", "+ Hinzufügen")).clicked() {
            let name = if app.new_patch_name.trim().is_empty() { k.as_str().to_string() } else { app.new_patch_name.trim().to_string() };
            app.active_patch = name.clone();
            if !app.project.patches.rules.iter().any(|r| r.name == name) {
                app.project.patches.rules.push(PatchRule { name, kind: k, select: Selector::Seeds { points: vec![] } });
            }
            app.new_patch_name.clear();
        }
    });
    ui.label(
        RichText::new(format!(
            "{} '{}'",
            app.lang.t("Click segments in the 3D view to assign them to", "Segmente in der 3D-Ansicht anklicken, um sie zuzuordnen zu"),
            app.active_patch
        ))
        .color(egui::Color32::from_rgb(120, 180, 255)),
    );
    ui.separator();
    side_rules(app, ui, false);
}

/// Quick rules: "the segment at the left side is the inlet".
fn side_rules(app: &mut App, ui: &mut egui::Ui, planar: bool) {
    let lang = app.lang;
    egui::CollapsingHeader::new(app.lang.t("Assign by position (side of the bounding box)", "Nach Lage zuordnen (Seite der Bounding Box)")).show(ui, |ui| {
        for side in Side::ALL {
            if planar && matches!(side, Side::ZMin | Side::ZMax) {
                continue;
            }
            ui.horizontal(|ui| {
                ui.label(side_name(lang, side, planar));
                let current = app.project.patches.rules.iter().rev().find(|r| r.select == Selector::Side { side }).map(|r| r.kind);
                let mut k: Option<PatchKind> = current;
                egui::ComboBox::from_id_salt(format!("side{side:?}"))
                    .selected_text(k.map(|k| kind_name(lang, k)).unwrap_or("–"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut k, None, "–");
                        for kk in [PatchKind::Inlet, PatchKind::Outlet, PatchKind::Wall, PatchKind::Symmetry, PatchKind::Farfield, PatchKind::Patch] {
                            ui.selectable_value(&mut k, Some(kk), kind_name(lang, kk));
                        }
                    });
                if k != current {
                    app.project.patches.rules.retain(|r| r.select != Selector::Side { side });
                    if let Some(kk) = k {
                        let name = match kk {
                            PatchKind::Inlet => "inlet".to_string(),
                            PatchKind::Outlet => "outlet".to_string(),
                            other => format!("{}_{}", other.as_str(), side.as_str()),
                        };
                        app.project.patches.rules.push(PatchRule { name, kind: kk, select: Selector::Side { side } });
                    }
                    app.after_settings_change();
                }
            });
        }
    });
}

/// 3D click: assign the clicked segment to the active patch.
pub fn on_pick(app: &mut App, origin: Vec3, dir: Vec3) {
    if app.step != Step::Regions || app.show_result {
        return;
    }
    let Some(s) = &app.surface else { return };
    let Some((t, _)) = s.mesh.pick(origin.as_dvec3(), dir.as_dvec3()) else { return };
    let seg = s.patched.segments[t];
    let seed = s.mesh.tri_centroid(t).to_array();
    // drop seeds of other rules that point into the same segment
    let mesh = &s.mesh;
    let segs = &s.patched.segments;
    for r in &mut app.project.patches.rules {
        if let Selector::Seeds { points } = &mut r.select {
            points.retain(|p| mesh.nearest_triangle(DVec3::from(*p)).map(|tt| segs[tt] != seg).unwrap_or(true));
        }
    }
    let name = app.active_patch.clone();
    if name != app.project.patches.default_name {
        let kind = app
            .project
            .patches
            .rules
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.kind)
            .unwrap_or_else(|| guess_kind(&name));
        match app.project.patches.rules.iter_mut().find(|r| r.name == name && matches!(r.select, Selector::Seeds { .. })) {
            Some(r) => {
                if let Selector::Seeds { points } = &mut r.select {
                    points.push(seed);
                }
            }
            None => app.project.patches.rules.push(PatchRule { name, kind, select: Selector::Seeds { points: vec![seed] } }),
        }
    }
    app.project.patches.rules.retain(|r| !matches!(&r.select, Selector::Seeds { points } if points.is_empty()) || r.name == app.active_patch);
    app.refresh_surface(false);
}

fn guess_kind(name: &str) -> PatchKind {
    let n = name.to_lowercase();
    if n.contains("in") && !n.contains("int") {
        PatchKind::Inlet
    } else if n.contains("out") || n.contains("aus") {
        PatchKind::Outlet
    } else if n.contains("sym") {
        PatchKind::Symmetry
    } else {
        PatchKind::Wall
    }
}

fn body_length(app: &App) -> f64 {
    if let Some(s) = &app.surface {
        let (a, b) = s.mesh.bbox();
        let d = b - a;
        return d.x.max(d.y).max(d.z);
    }
    if app.image.is_some() {
        return app.project.image.width;
    }
    let d = app.bbox.1 - app.bbox.0;
    d.x.max(d.y).max(d.z).max(1e-6) as f64
}

fn body_diag(app: &App) -> f64 {
    if let Some(s) = &app.surface {
        return s.mesh.diagonal();
    }
    if app.image.is_some() {
        return app.project.image.width;
    }
    (app.bbox.1 - app.bbox.0).length().max(1e-6) as f64
}

pub fn step_physics(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    if !compact {
        heading(ui, app.lang.t("4 · Physics", "4 · Physik"));
    }
    let planar = app.project.input.kind == InputKind::Image;
    question(ui, app.lang.t("What do you want to simulate?", "Was willst du berechnen?"));
    let mut a = app.project.physics.application;
    ui.horizontal(|ui| {
        ui.radio_value(&mut a, Application::Cfd, "CFD");
        ui.radio_value(&mut a, Application::Fem, app.lang.t("FEM (structure)", "FEM (Struktur)"));
        ui.radio_value(&mut a, Application::Multiphysics, app.lang.t("Multiphysics", "Multiphysik"));
    });
    if a != app.project.physics.application {
        app.project.physics.application = a;
        match a {
            Application::Fem => {
                app.project.physics.domain = FlowDomain::Internal;
                app.project.mesh.boundary_layer.enabled = false;
                if app.project.mesh.order == 1 {
                    app.project.mesh.order = 2;
                }
                if !app.project.export.formats.contains(&ExportFormat::Inp) {
                    app.project.export.formats.push(ExportFormat::Inp);
                }
            }
            Application::Multiphysics => {
                app.project.physics.solid_region = true;
                app.project.mesh.order = 1;
            }
            Application::Cfd => {
                app.project.physics.solid_region = false;
                app.project.mesh.order = 1;
            }
        }
    }
    let fem = app.project.physics.application == Application::Fem;
    if !planar && !fem {
        question(ui, app.lang.t("Does the fluid flow around the part or through it?", "Strömt das Fluid um das Bauteil herum oder hindurch?"));
        ui.radio_value(&mut app.project.physics.domain, FlowDomain::External, app.lang.t("Around it – virtual wind tunnel (car, wing, building)", "Herum – virtueller Windkanal (Auto, Flügel, Gebäude)"));
        ui.radio_value(&mut app.project.physics.domain, FlowDomain::Internal, app.lang.t("Through it – the surface encloses the fluid (pipe, duct, valve)", "Hindurch – die Oberfläche umschließt das Fluid (Rohr, Kanal, Ventil)"));
    }
    if app.project.physics.application == Application::Multiphysics && !planar {
        ui.checkbox(
            &mut app.project.physics.solid_region,
            app.lang.t("Also mesh the solid, with a conformal interface (heat transfer, FSI)", "Festkörper mitvernetzen, mit konformem Interface (Wärmeübergang, FSI)"),
        );
    }
    if fem {
        hint(ui, app.lang.t("The part is meshed as a solid. Second-order elements give much better stresses.", "Das Bauteil wird als Festkörper vernetzt. Elemente 2. Ordnung liefern deutlich bessere Spannungen."));
        return;
    }
    question(ui, app.lang.t("Where does the flow come from?", "Von wo kommt die Strömung?"));
    let mut dir = app.project.physics.flow_direction;
    egui::ComboBox::from_id_salt("flowdir")
        .selected_text(format!("{dir:?}"))
        .show_ui(ui, |ui| {
            let opts: &[(Axis, &str, &str)] = &[
                (Axis::PlusX, "from the left (+x)", "von links (+x)"),
                (Axis::MinusX, "from the right (−x)", "von rechts (−x)"),
                (Axis::PlusY, "+y", "+y"),
                (Axis::MinusY, "−y", "−y"),
                (Axis::PlusZ, "from below (+z)", "von unten (+z)"),
                (Axis::MinusZ, "from above (−z)", "von oben (−z)"),
            ];
            for (ax, en, de) in opts {
                if planar && matches!(ax, Axis::PlusZ | Axis::MinusZ) {
                    continue;
                }
                ui.selectable_value(&mut dir, *ax, if app.lang == Lang::De { *de } else { *en });
            }
        });
    if dir != app.project.physics.flow_direction {
        app.project.physics.flow_direction = dir;
        app.after_settings_change();
    }
    if app.project.physics.domain == FlowDomain::External && !planar {
        egui::CollapsingHeader::new(app.lang.t("Wind tunnel size (in body lengths)", "Windkanal-Größe (in Körperlängen)")).default_open(!compact).show(ui, |ui| {
            let t = &mut app.project.physics.tunnel;
            egui::Grid::new("tunnel").num_columns(2).show(ui, |ui| {
                ui.label(if app.lang == Lang::De { "Vorlauf" } else { "Upstream" });
                ui.add(egui::DragValue::new(&mut t.upstream).speed(0.1).range(0.5..=50.0));
                ui.end_row();
                ui.label(if app.lang == Lang::De { "Nachlauf" } else { "Downstream" });
                ui.add(egui::DragValue::new(&mut t.downstream).speed(0.1).range(0.5..=100.0));
                ui.end_row();
                ui.label(if app.lang == Lang::De { "Seitlich" } else { "Lateral" });
                ui.add(egui::DragValue::new(&mut t.lateral).speed(0.1).range(0.5..=50.0));
                ui.end_row();
            });
            ui.checkbox(&mut t.ground, if app.lang == Lang::De { "Boden direkt unter dem Körper (Fahrzeug, Gebäude)" } else { "Ground right below the body (vehicle, building)" });
        });
    }
    question(ui, app.lang.t("Which fluid, how fast?", "Welches Fluid, wie schnell?"));
    let f = &mut app.project.physics.flow;
    ui.horizontal(|ui| {
        if ui.selectable_label((f.nu - 1.5e-5).abs() < 1e-9, if app.lang == Lang::De { "Luft" } else { "Air" }).clicked() {
            f.nu = 1.5e-5;
        }
        if ui.selectable_label((f.nu - 1.0e-6).abs() < 1e-12, if app.lang == Lang::De { "Wasser" } else { "Water" }).clicked() {
            f.nu = 1.0e-6;
        }
        ui.label("ν");
        ui.add(egui::DragValue::new(&mut f.nu).speed(1e-7).range(1e-9..=1.0).custom_formatter(|x, _| format!("{x:.2e} m²/s")));
    });
    ui.horizontal(|ui| {
        ui.label(if app.lang == Lang::De { "Geschwindigkeit" } else { "Velocity" });
        ui.add(egui::DragValue::new(&mut f.velocity).speed(0.1).range(0.0..=1e4).suffix(" m/s"));
    });
    let blen = body_length(app);
    let f = &mut app.project.physics.flow;
    ui.horizontal(|ui| {
        ui.label(if app.lang == Lang::De { "Bezugslänge" } else { "Reference length" });
        len_drag(ui, &mut f.length, blen);
    });
    let len = if f.length > 0.0 { f.length } else { blen };
    let (h, re) = first_cell_height(f.yplus, f.velocity, len, f.nu);
    ui.label(format!("Re = {re:.3e}"));

    question(ui, app.lang.t("How should walls be resolved?", "Wie sollen die Wände aufgelöst werden?"));
    let mut wt = if !app.project.mesh.boundary_layer.enabled {
        0
    } else if app.project.physics.flow.yplus <= 2.0 {
        2
    } else {
        1
    };
    let before = wt;
    ui.radio_value(&mut wt, 0, app.lang.t("No prism layers (quick look, laminar)", "Keine Prismenschichten (schneller Überblick, laminar)"));
    ui.radio_value(&mut wt, 1, app.lang.t("Wall functions: y+ ≈ 30–100 (k-ε, k-ω SST with wall functions)", "Wandfunktionen: y+ ≈ 30–100 (k-ε, k-ω SST mit Wandfunktionen)"));
    ui.radio_value(&mut wt, 2, app.lang.t("Resolved boundary layer: y+ ≈ 1 (k-ω SST, transition)", "Aufgelöste Grenzschicht: y+ ≈ 1 (k-ω SST, Transition)"));
    if wt != before {
        match wt {
            0 => app.project.mesh.boundary_layer.enabled = false,
            1 => {
                app.project.mesh.boundary_layer.enabled = true;
                app.project.physics.flow.yplus = 30.0;
                app.project.mesh.boundary_layer.layers = 5;
            }
            _ => {
                app.project.mesh.boundary_layer.enabled = true;
                app.project.physics.flow.yplus = 1.0;
                app.project.mesh.boundary_layer.layers = 15;
                app.project.mesh.boundary_layer.growth = 1.2;
            }
        }
    }
    if app.project.mesh.boundary_layer.enabled {
        ui.horizontal(|ui| {
            ui.label("y+");
            ui.add(egui::DragValue::new(&mut app.project.physics.flow.yplus).speed(0.1).range(0.1..=500.0));
            ui.label(format!("→ {} {}", app.lang.t("first cell", "erste Zelle"), fmt_len(h)));
        });
    }
    if app.project.physics.domain == FlowDomain::External || planar {
        question(ui, app.lang.t("Is the wake behind the body important?", "Ist der Nachlauf hinter dem Körper wichtig?"));
        let had = app.project.mesh.refinements.iter().any(|r| is_wake(app, r));
        let mut w = had;
        ui.checkbox(&mut w, app.lang.t("Yes – refine the wake region", "Ja – Nachlaufgebiet verfeinern"));
        if w != had {
            if w {
                add_wake(app);
            } else {
                let keep: Vec<bool> = app.project.mesh.refinements.iter().map(|r| !is_wake(app, r)).collect();
                let mut it = keep.iter();
                app.project.mesh.refinements.retain(|_| *it.next().unwrap());
            }
        }
    }
}

/// The wake box is the refinement box that starts at the downstream end of the body.
fn is_wake(app: &App, r: &Refinement) -> bool {
    let Refinement::Box { min, max, .. } = r else { return false };
    let side = app.project.physics.flow_direction.inlet_side().opposite();
    let ax = side.axis();
    let ctx = app.intent_context();
    let (lo, hi) = match (ctx.bbox_min, ctx.bbox_max) {
        (Some(a), Some(b)) => (a, b),
        _ => return false,
    };
    let ext = (hi[ax] - lo[ax]).abs().max(1e-12);
    if side.sign() > 0.0 {
        (min[ax] - hi[ax]).abs() < 1e-6 * ext
    } else {
        (max[ax] - lo[ax]).abs() < 1e-6 * ext
    }
}

fn add_wake(app: &mut App) {
    let ctx = app.intent_context();
    let (a, b) = match (ctx.bbox_min, ctx.bbox_max) {
        (Some(a), Some(b)) => (a, b),
        _ => {
            let w = app.project.image.width;
            ([0.3 * w, 0.0, -1.0], [0.6 * w, 0.4 * w, 1.0])
        }
    };
    let act = intent::Action::RefineBodySide { side: app.project.physics.flow_direction.inlet_side().opposite(), fraction: 2.0, wake: true };
    let c = intent::Context { bbox_min: Some(a), bbox_max: Some(b), planar: ctx.planar };
    act.apply(&mut app.project, &c);
}

pub fn step_mesh(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    if !compact {
        heading(ui, app.lang.t("5 · Mesh settings", "5 · Netz-Einstellungen"));
    }
    let planar = app.project.input.kind == InputKind::Image;
    let diag = body_diag(app);
    let m = &mut app.project.mesh;
    if !planar {
        question(ui, if app.lang == Lang::De { "Welches Netz brauchst du?" } else { "Which mesh do you need?" });
        ui.radio_value(&mut m.dimension, MeshDimension::Volume, if app.lang == Lang::De { "Volumennetz (CFD, FEM-Volumen)" } else { "Volume mesh (CFD, solid FEM)" });
        ui.radio_value(&mut m.dimension, MeshDimension::Surface, if app.lang == Lang::De { "Schalen-/Oberflächennetz (FEM-Schalen, Export)" } else { "Shell / surface mesh (FEM shells, export)" });
        if app.project.input.kind == InputKind::Surface {
            question(ui, if app.lang == Lang::De { "Die Eingabedreiecke übernehmen oder neu vernetzen?" } else { "Keep the input triangles or remesh?" });
            ui.radio_value(&mut m.surface_mode, SurfaceMode::Remesh, if app.lang == Lang::De { "Neu vernetzen (bessere Elemente, empfohlen)" } else { "Remesh (better elements, recommended)" });
            ui.radio_value(&mut m.surface_mode, SurfaceMode::KeepInput, if app.lang == Lang::De { "Übernehmen (exakt, schnell; STL muss gut sein)" } else { "Keep (exact, fast; STL must be good)" });
        }
    }
    question(ui, if app.lang == Lang::De { "Wie fein?" } else { "How fine?" });
    let auto = if planar { diag / 120.0 } else { diag / 50.0 };
    ui.horizontal(|ui| {
        for (label_en, label_de, f) in [("coarse", "grob", 2.0), ("medium", "mittel", 1.0), ("fine", "fein", 0.5), ("very fine", "sehr fein", 0.25)] {
            let target = auto * f;
            let sel = (m.size_surface - target).abs() < 1e-12 * diag.max(1.0) || (f == 1.0 && m.size_surface == 0.0);
            if ui.selectable_label(sel, if app.lang == Lang::De { label_de } else { label_en }).clicked() {
                m.size_surface = if f == 1.0 { 0.0 } else { target };
            }
        }
    });
    egui::Grid::new("sizes").num_columns(2).show(ui, |ui| {
        ui.label(if app.lang == Lang::De { "Elementgröße Oberfläche" } else { "Surface element size" });
        len_drag(ui, &mut m.size_surface, auto);
        ui.end_row();
        ui.label(if app.lang == Lang::De { "Größte Elemente (Fernfeld)" } else { "Largest elements (far field)" });
        len_drag(ui, &mut m.size_max, auto * 8.0);
        ui.end_row();
        if !planar {
            ui.label(if app.lang == Lang::De { "Elemente pro Krümmungskreis" } else { "Elements per curvature circle" });
            ui.add(egui::DragValue::new(&mut m.curvature_elements).range(0..=200));
            ui.end_row();
        }
    });
    hint(ui, &format!("auto: {}", fmt_len(if m.size_surface > 0.0 { m.size_surface } else { auto })));

    question(ui, if app.lang == Lang::De { "Welche Elemente?" } else { "Which elements?" });
    ui.horizontal(|ui| {
        ui.radio_value(&mut m.element_2d, Element2D::Triangle, if app.lang == Lang::De { "Dreiecke" } else { "Triangles" });
        ui.radio_value(&mut m.element_2d, Element2D::Quad, if app.lang == Lang::De { "Vierecke" } else { "Quads" });
    });
    if !planar && m.dimension == MeshDimension::Volume {
        ui.radio_value(&mut m.element_3d, Element3D::Tetra, if app.lang == Lang::De { "Tetraeder (robust)" } else { "Tetrahedra (robust)" });
        ui.radio_value(&mut m.element_3d, Element3D::HexSubdivision, if app.lang == Lang::De { "Reine Hexaeder durch Unterteilung (mehr Zellen, schlechtere Qualität)" } else { "All hexahedra by subdivision (more cells, lower quality)" });
        ui.radio_value(&mut m.element_3d, Element3D::HexDominant, if app.lang == Lang::De { "Hex-dominant (experimentell)" } else { "Hex-dominant (experimental)" });
        hint(ui, if app.lang == Lang::De { "Polyeder (OpenFOAM) kommen in Phase 2." } else { "Polyhedra (OpenFOAM) arrive in phase 2." });
    }
    ui.horizontal(|ui| {
        ui.label(if app.lang == Lang::De { "Ordnung" } else { "Order" });
        ui.radio_value(&mut m.order, 1, "linear");
        ui.radio_value(&mut m.order, 2, if app.lang == Lang::De { "quadratisch (FEM)" } else { "quadratic (FEM)" });
    });
    if m.order == 2 && app.project.physics.application == Application::Cfd {
        hint(ui, if app.lang == Lang::De { "Finite-Volumen-Löser (OpenFOAM, SU2) brauchen lineare Zellen." } else { "Finite-volume solvers (OpenFOAM, SU2) need linear cells." });
    }
    let m = &mut app.project.mesh;
    if app.project.physics.application != Application::Fem {
        egui::CollapsingHeader::new(if app.lang == Lang::De { "Grenzschicht (Prismen)" } else { "Boundary layer (prisms)" }).default_open(m.boundary_layer.enabled).show(ui, |ui| {
            let bl = &mut m.boundary_layer;
            ui.checkbox(&mut bl.enabled, if app.lang == Lang::De { "Prismenschichten an Wänden" } else { "Prism layers at walls" });
            ui.add_enabled_ui(bl.enabled, |ui| {
                egui::Grid::new("bl").num_columns(2).show(ui, |ui| {
                    ui.label(if app.lang == Lang::De { "Schichten" } else { "Layers" });
                    ui.add(egui::DragValue::new(&mut bl.layers).range(1..=60));
                    ui.end_row();
                    ui.label(if app.lang == Lang::De { "Wachstum" } else { "Growth" });
                    ui.add(egui::DragValue::new(&mut bl.growth).speed(0.01).range(1.0..=2.5));
                    ui.end_row();
                    ui.label(if app.lang == Lang::De { "Erste Zellhöhe" } else { "First cell height" });
                    len_drag(ui, &mut bl.first_height, auto * 0.01);
                    ui.end_row();
                });
                hint(ui, if app.lang == Lang::De { "auto = aus y+ und Strömung (Schritt 4)" } else { "auto = from y+ and flow (step 4)" });
                if !planar {
                    hint(ui, if app.lang == Lang::De { "3D: Schichten wachsen an allen Wänden; Öffnungen (Einlass/Auslass) bleiben frei." } else { "3D: layers grow on all walls; openings (inlet/outlet) stay free." });
                }
            });
        });
    }
    egui::CollapsingHeader::new(if app.lang == Lang::De { "Lokale Verfeinerung" } else { "Local refinement" }).show(ui, |ui| {
        let mut remove = None;
        for (i, r) in app.project.mesh.refinements.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                match r {
                    Refinement::Box { min, max, size } => {
                        ui.label("Box");
                        for k in 0..3 {
                            ui.add(egui::DragValue::new(&mut min[k]).speed(diag * 0.005).max_decimals(4));
                        }
                        ui.label("–");
                        for k in 0..3 {
                            ui.add(egui::DragValue::new(&mut max[k]).speed(diag * 0.005).max_decimals(4));
                        }
                        len_drag(ui, size, auto);
                    }
                    Refinement::Sphere { center, radius, size } => {
                        ui.label(if app.lang == Lang::De { "Kugel" } else { "Sphere" });
                        for k in 0..3 {
                            ui.add(egui::DragValue::new(&mut center[k]).speed(diag * 0.005).max_decimals(4));
                        }
                        ui.label("r");
                        len_drag(ui, radius, diag * 0.1);
                        len_drag(ui, size, auto);
                    }
                    Refinement::Patch { name, size, distance } => {
                        ui.label("Patch");
                        ui.add(egui::TextEdit::singleline(name).desired_width(80.0));
                        len_drag(ui, size, auto);
                        ui.label(if app.lang == Lang::De { "Abstand" } else { "dist." });
                        len_drag(ui, distance, auto * 5.0);
                    }
                }
                if ui.small_button("✖").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            app.project.mesh.refinements.remove(i);
        }
        let c = (app.bbox.0 + app.bbox.1) * 0.5;
        let h = (app.bbox.1 - app.bbox.0) * 0.25;
        ui.horizontal(|ui| {
            if ui.button("+ Box").clicked() {
                app.project.mesh.refinements.push(Refinement::Box { min: (c - h).as_dvec3().to_array(), max: (c + h).as_dvec3().to_array(), size: auto * 0.5 });
            }
            if ui.button(if app.lang == Lang::De { "+ Kugel" } else { "+ Sphere" }).clicked() {
                app.project.mesh.refinements.push(Refinement::Sphere { center: c.as_dvec3().to_array(), radius: h.length() as f64, size: auto * 0.5 });
            }
            if ui.button("+ Patch").clicked() {
                let name = app.active_patch.clone();
                app.project.mesh.refinements.push(Refinement::Patch { name, size: auto * 0.4, distance: auto * 5.0 });
            }
        });
    });
    egui::CollapsingHeader::new(if app.lang == Lang::De { "Algorithmen & Leistung" } else { "Algorithms & performance" }).show(ui, |ui| {
        let m = &mut app.project.mesh;
        egui::ComboBox::from_id_salt("alg3d").selected_text(format!("{:?}", m.algorithm_3d)).show_ui(ui, |ui| {
            ui.selectable_value(&mut m.algorithm_3d, Algorithm3D::Hxt, "HXT (parallel Delaunay)");
            ui.selectable_value(&mut m.algorithm_3d, Algorithm3D::Delaunay, "Delaunay");
            ui.selectable_value(&mut m.algorithm_3d, Algorithm3D::Frontal, "Frontal (Netgen)");
        });
        ui.checkbox(&mut m.optimize, if app.lang == Lang::De { "Netz optimieren" } else { "Optimise mesh" });
        ui.horizontal(|ui| {
            ui.label(if app.lang == Lang::De { "CPU-Threads (0 = alle)" } else { "CPU threads (0 = all)" });
            ui.add(egui::DragValue::new(&mut m.threads).range(0..=256));
        });
        hint(
            ui,
            if app.lang == Lang::De {
                "Vernetzt wird auf der CPU (Gmsh, parallel); die GPU zeichnet die Ansicht."
            } else {
                "Meshing runs on the CPU (Gmsh, parallel); the GPU draws the view."
            },
        );
    });
}

pub fn step_export(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, app.lang.t("6 · Export formats", "6 · Exportformate"));
    question(ui, app.lang.t("Which solver will use the mesh?", "Welcher Löser nutzt das Netz?"));
    let groups: [(&str, &str, &[ExportFormat]); 4] = [
        ("CFD", "CFD", &[ExportFormat::OpenFoam, ExportFormat::Su2, ExportFormat::Cgns]),
        ("FEM", "FEM", &[ExportFormat::Inp, ExportFormat::Bdf, ExportFormat::Med, ExportFormat::Unv]),
        ("Neutral / viewing", "Neutral / Ansicht", &[ExportFormat::Msh, ExportFormat::Vtu, ExportFormat::Vtk, ExportFormat::Stl]),
        ("", "", &[]),
    ];
    for (en, de, fmts) in groups {
        if fmts.is_empty() {
            continue;
        }
        ui.label(RichText::new(app.lang.t(en, de)).strong());
        for f in fmts {
            let mut on = app.project.export.formats.contains(f);
            if ui.checkbox(&mut on, f.label()).changed() {
                if on {
                    app.project.export.formats.push(*f);
                } else {
                    app.project.export.formats.retain(|x| x != f);
                }
            }
        }
    }
    hint(ui, app.lang.t("Fluent and Elmer writers arrive in phase 2 (Fluent reads CGNS; Elmer converts .msh with ElmerGrid).", "Fluent- und Elmer-Writer kommen in Phase 2 (Fluent liest CGNS; Elmer wandelt .msh mit ElmerGrid um)."));
    ui.separator();
    egui::Grid::new("exp").num_columns(2).show(ui, |ui| {
        ui.label(app.lang.t("Output folder (next to the project)", "Ausgabeordner (neben dem Projekt)"));
        ui.text_edit_singleline(&mut app.project.export.output_dir);
        ui.end_row();
        ui.label(app.lang.t("File name", "Dateiname"));
        ui.add(egui::TextEdit::singleline(&mut app.project.export.basename).hint_text(app.project.name.clone()));
        ui.end_row();
        ui.label(".msh");
        ui.horizontal(|ui| {
            ui.radio_value(&mut app.project.export.msh_version, 4.1, "4.1");
            ui.radio_value(&mut app.project.export.msh_version, 2.2, "2.2");
        });
        ui.end_row();
    });
    ui.checkbox(&mut app.project.export.ascii, app.lang.t("ASCII where possible", "ASCII, wo möglich"));
    let path = app.project_path.clone().unwrap_or_else(|| app.default_project_path());
    hint(ui, &format!("{} {}", app.lang.t("Project file:", "Projektdatei:"), path.display()));
}

fn step_run(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, app.lang.t("7 · Generate mesh", "7 · Vernetzen"));
    let running = app.worker.as_ref().is_some_and(|w| !w.finished);
    if running {
        ui.add(egui::ProgressBar::new(app.progress.1).show_percentage().text(app.progress.0.clone()));
        if ui.button(app.lang.t("■ Cancel", "■ Abbrechen")).clicked() {
            if let Some(w) = &mut app.worker {
                w.kill();
            }
            app.warn(app.lang.t("Cancelled.", "Abgebrochen.").to_string());
        }
        ui.spinner();
    } else {
        if ui.add(egui::Button::new(RichText::new(app.lang.t("▶ Generate mesh", "▶ Netz erzeugen")).strong().size(16.0)).min_size(egui::vec2(200.0, 32.0))).clicked() {
            let ctx = ui.ctx().clone();
            app.start_meshing(&ctx);
        }
        hint(ui, app.lang.t("The project is saved first; meshing runs in a separate process.", "Das Projekt wird zuerst gespeichert; vernetzt wird in einem eigenen Prozess."));
    }
    summary(app, ui);
}

fn summary(app: &mut App, ui: &mut egui::Ui) {
    let p = &app.project;
    let lang = app.lang;
    let de = lang == Lang::De;
    ui.separator();
    ui.label(RichText::new(if de { "Zusammenfassung" } else { "Summary" }).strong());
    let app_s = match p.physics.application {
        Application::Cfd => "CFD",
        Application::Fem => "FEM",
        Application::Multiphysics => if de { "Multiphysik" } else { "Multiphysics" },
    };
    let dom = match p.physics.domain {
        FlowDomain::External => if de { "außen (Windkanal)" } else { "external (wind tunnel)" },
        FlowDomain::Internal => if de { "innen" } else { "internal" },
    };
    ui.label(format!("{app_s} · {dom}"));
    ui.label(format!(
        "{}: {:?} · {:?} · {} {}",
        if de { "Netz" } else { "Mesh" },
        p.mesh.dimension,
        p.mesh.element_3d,
        if de { "Ordnung" } else { "order" },
        p.mesh.order
    ));
    if p.mesh.boundary_layer.enabled {
        ui.label(format!("{}: {} × {:.2}, y+ {}", if de { "Grenzschicht" } else { "Boundary layer" }, p.mesh.boundary_layer.layers, p.mesh.boundary_layer.growth, p.physics.flow.yplus));
    }
    ui.label(format!("Export: {}", p.export.formats.iter().map(|f| f.extension()).collect::<Vec<_>>().join(", ")));
}

fn step_quality(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, app.lang.t("8 · Quality & results", "8 · Qualität & Ergebnis"));
    let Some(r) = app.result.clone() else {
        hint(ui, app.lang.t("No mesh yet.", "Noch kein Netz."));
        return;
    };
    let s = &r.stats;
    egui::Grid::new("stats").num_columns(2).striped(true).show(ui, |ui| {
        ui.label(app.lang.t("Cells", "Zellen"));
        ui.label(format!("{}", s.cells));
        ui.end_row();
        ui.label(app.lang.t("Points", "Punkte"));
        ui.label(format!("{}", s.points));
        ui.end_row();
        for (t, n) in &s.cell_types {
            ui.label(format!("  {t}"));
            ui.label(format!("{n}"));
            ui.end_row();
        }
        ui.label(app.lang.t("Quality min / mean", "Qualität min / Mittel"));
        ui.label(format!("{:.3} / {:.3}", s.quality_min, s.quality_mean));
        ui.end_row();
        ui.label(app.lang.t("Poor (< 0.1) / inverted", "Schlecht (< 0,1) / invertiert"));
        ui.label(format!("{} / {}", s.poor_cells, s.invalid_cells));
        ui.end_row();
        ui.label(app.lang.t("Time", "Zeit"));
        ui.label(format!("{:.1} s", r.seconds));
        ui.end_row();
    });
    // histogram
    ui.label(RichText::new(app.lang.t("Quality distribution (scaled Jacobian, 1 = ideal)", "Qualitätsverteilung (skalierte Jacobi-Determinante, 1 = ideal)")).small());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(340.0), 70.0), egui::Sense::hover());
    let maxc = s.quality_histogram.iter().copied().max().unwrap_or(1).max(1) as f32;
    let n = s.quality_histogram.len().max(1) as f32;
    let w = rect.width() / n;
    for (i, &c) in s.quality_histogram.iter().enumerate() {
        let h = (c as f32 / maxc).sqrt() * rect.height();
        let col = viewer::quality_color((i as f32 + 0.5) / n);
        let r2 = egui::Rect::from_min_max(egui::pos2(rect.left() + i as f32 * w + 1.0, rect.bottom() - h), egui::pos2(rect.left() + (i as f32 + 1.0) * w - 1.0, rect.bottom()));
        ui.painter().rect_filled(r2, 1.0, egui::Color32::from_rgb((col[0] * 255.0) as u8, (col[1] * 255.0) as u8, (col[2] * 255.0) as u8));
    }
    ui.label(RichText::new(app.lang.t("Patches", "Patches")).strong());
    let mut vis_changed = false;
    let planar = s.dim == 2;
    egui::Grid::new("pstats").num_columns(4).striped(true).show(ui, |ui| {
        if planar {
            for (i, name) in s.regions.iter().enumerate() {
                let c = viewer::palette(i + 3);
                if let Some(v) = app.patch_visible.get_mut(i) {
                    vis_changed |= ui.checkbox(v, "").changed();
                }
                ui.label(RichText::new(format!("■ {name}")).color(egui::Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8)));
                ui.label(app.lang.t("region", "Bereich"));
                ui.label("");
                ui.end_row();
            }
        }
        for (i, (name, kind, nf)) in s.patches.iter().enumerate() {
            let c = viewer::palette(i);
            if !planar {
                if let Some(v) = app.patch_visible.get_mut(i) {
                    vis_changed |= ui.checkbox(v, "").changed();
                }
            } else {
                ui.label("");
            }
            ui.label(RichText::new(format!("■ {name}")).color(egui::Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8)));
            ui.label(kind);
            ui.label(format!("{nf}"));
            ui.end_row();
        }
    });
    if vis_changed {
        app.need_result_upload = true;
    }
    for f in &r.openfoam {
        ui.label(RichText::new(format!("OpenFOAM {}", f.region)).strong());
        ui.label(format!(
            "{}: max {:.1}° ({} > 70°), {} {:.1}°",
            app.lang.t("non-orthogonality", "Nicht-Orthogonalität"),
            f.max_non_orthogonality_deg,
            f.non_ortho_over_70,
            app.lang.t("mean", "Mittel"),
            f.avg_non_orthogonality_deg
        ));
        let ok = f.ok();
        ui.colored_label(
            if ok { egui::Color32::from_rgb(120, 200, 120) } else { egui::Color32::from_rgb(240, 140, 90) },
            if ok { app.lang.t("closed cells, positive volumes ✔", "geschlossene Zellen, positive Volumen ✔") } else { app.lang.t("check the warnings", "Warnungen prüfen") },
        );
    }
    if !r.warnings.is_empty() {
        ui.label(RichText::new(app.lang.t("Warnings", "Warnungen")).strong());
        for w in &r.warnings {
            ui.colored_label(egui::Color32::from_rgb(240, 170, 90), w);
        }
    }
    ui.label(RichText::new(app.lang.t("Files", "Dateien")).strong());
    for e in &r.exports {
        ui.label(RichText::new(e).small());
    }
    if let Some(first) = r.exports.first() {
        if ui.button(app.lang.t("📁 Open output folder", "📁 Ausgabeordner öffnen")).clicked() {
            let p = std::path::Path::new(first);
            let dir = p.parent().unwrap_or(p);
            open_folder(dir);
        }
    }
}

fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

/// Toolbar above the 3D view.
pub fn view_toolbar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        if app.preview.is_some() {
            let before = app.show_result;
            ui.selectable_value(&mut app.show_result, false, app.lang.t("Input", "Eingabe"));
            ui.selectable_value(&mut app.show_result, true, app.lang.t("Mesh", "Netz"));
            if before != app.show_result {
                viewer::set_visible(&app.rs, "result", app.show_result);
                viewer::set_visible(&app.rs, "cut", app.show_result);
                viewer::set_visible(&app.rs, "input", !app.show_result);
                viewer::set_visible(&app.rs, "problems", !app.show_result);
                app.last_crinkle = None;
            }
            ui.separator();
        }
        if ui.button(app.lang.t("⛶ Fit", "⛶ Alles")).clicked() {
            app.cam.fit(app.bbox.0, app.bbox.1);
        }
        ui.checkbox(&mut app.show_lines, app.lang.t("Lines", "Linien"));
        ui.separator();
        ui.checkbox(&mut app.clip.enabled, app.lang.t("Cut", "Schnitt"));
        if app.clip.enabled {
            for (i, a) in ["x", "y", "z"].iter().enumerate() {
                ui.selectable_value(&mut app.clip.axis, i, *a);
            }
            ui.add(egui::Slider::new(&mut app.clip.position, 0.0..=1.0).show_value(false));
            ui.checkbox(&mut app.clip.flip, "↔");
            if app.preview.as_ref().is_some_and(|p| p.meta.cells_included) && app.show_result {
                ui.checkbox(&mut app.color_quality, app.lang.t("quality colours", "Qualitätsfarben"));
            }
        }
    });
}

pub fn log_panel(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(app.lang.t("Log", "Protokoll")).strong());
        if ui.small_button(app.lang.t("clear", "leeren")).clicked() {
            app.log.clear();
        }
    });
    egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
        for (k, m) in &app.log {
            let col = match k {
                LogKind::Info => ui.visuals().text_color(),
                LogKind::Warn => egui::Color32::from_rgb(240, 180, 90),
                LogKind::Error => egui::Color32::from_rgb(240, 110, 100),
            };
            ui.label(RichText::new(m).monospace().size(11.5).color(col));
        }
    });
}

pub fn expert_panel(app: &mut App, ui: &mut egui::Ui) {
    ui.label(RichText::new(app.lang.t("All settings", "Alle Einstellungen")).strong().size(15.0));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::CollapsingHeader::new(app.lang.t("Physics", "Physik")).default_open(true).show(ui, |ui| step_physics(app, ui, true));
        egui::CollapsingHeader::new(app.lang.t("Mesh", "Netz")).default_open(true).show(ui, |ui| step_mesh(app, ui, true));
        egui::CollapsingHeader::new(app.lang.t("Project file (TOML)", "Projektdatei (TOML)")).show(ui, |ui| {
            let mut text = toml::to_string_pretty(&app.project).unwrap_or_default();
            ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_rows(20).desired_width(f32::INFINITY).interactive(false));
            hint(ui, app.lang.t("Run the same mesh from a terminal: freecfd-mesh run <project file>", "Das gleiche Netz im Terminal: freecfd-mesh run <Projektdatei>"));
        });
    });
}
