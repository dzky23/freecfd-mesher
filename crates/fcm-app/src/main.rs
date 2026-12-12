//! FreeCFD Mesher desktop application (egui + wgpu).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod imgedit;
mod viewer;
mod wizard;
mod worker;

use eframe::egui;
use fcm_core::image2d::{self, Labels, PlanarGeometry};
use fcm_core::intent::{self, Suggestion};
use fcm_core::patches::{assign_patches, PatchedSurface};
use fcm_core::project::*;
use fcm_core::trimesh::{RepairLog, SurfaceReport, TriMesh};
use fcm_core::volmesh::Preview;
use glam::Vec3;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    De,
    En,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Geometry,
    Check,
    Regions,
    Physics,
    Mesh,
    Export,
    Run,
    Quality,
}

/// Shown next to "Expert mode" (on hover) and in the Help menu.
const ALPHA_NOTE_EN: &str =
    "Alpha for testers: work in progress. Some modules are not tested yet, so check every mesh before you use it.";
const ALPHA_NOTE_DE: &str =
    "Alpha für Tester: in Arbeit. Einige Module sind noch nicht getestet, prüfe also jedes Netz, bevor du es verwendest.";

impl Lang {
    pub fn t<'a>(self, en: &'a str, de: &'a str) -> &'a str {
        if self == Lang::De {
            de
        } else {
            en
        }
    }
}

impl Step {
    pub const ALL: [Step; 8] =
        [Step::Geometry, Step::Check, Step::Regions, Step::Physics, Step::Mesh, Step::Export, Step::Run, Step::Quality];
    pub fn title(&self, l: Lang) -> &'static str {
        let (en, de) = match self {
            Step::Geometry => ("Geometry", "Geometrie"),
            Step::Check => ("Check & repair", "Prüfen & reparieren"),
            Step::Regions => ("Regions & patches", "Bereiche & Patches"),
            Step::Physics => ("Physics", "Physik"),
            Step::Mesh => ("Mesh settings", "Netz-Einstellungen"),
            Step::Export => ("Export formats", "Exportformate"),
            Step::Run => ("Generate mesh", "Vernetzen"),
            Step::Quality => ("Quality & results", "Qualität & Ergebnis"),
        };
        if l == Lang::De {
            de
        } else {
            en
        }
    }
}

pub struct Surface {
    pub path: PathBuf,
    pub mesh: TriMesh,
    pub report_raw: SurfaceReport,
    pub report: SurfaceReport,
    pub repair_log: Option<RepairLog>,
    pub patched: PatchedSurface,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Brush,
    Polygon,
    Boundary,
}

pub struct ImageState {
    pub path: PathBuf,
    pub rgb: image::RgbImage,
    pub labels: Labels,
    pub edited: bool,
    pub geom: Option<PlanarGeometry>,
    pub geom_err: Option<String>,
    pub tex_img: Option<egui::TextureHandle>,
    pub tex_lab: Option<egui::TextureHandle>,
    pub dirty_tex: bool,
    pub tool: Tool,
    pub sel_label: u16,
    pub brush: f32,
    pub poly: Vec<egui::Pos2>,
    pub sel_chain: Option<usize>,
    pub zoom: f32,
    pub pan: egui::Vec2,
    pub overlay: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Info,
    Warn,
    Error,
}

pub struct App {
    pub rs: egui_wgpu::RenderState,
    pub gpu_info: String,
    pub lang: Lang,
    pub expert: bool,
    pub step: Step,
    pub project: Project,
    pub project_path: Option<PathBuf>,
    pub surface: Option<Surface>,
    pub image: Option<ImageState>,
    pub cad_note: Option<String>,
    pub result: Option<worker::JobResult>,
    pub preview: Option<Preview>,
    pub show_result: bool,
    pub worker: Option<worker::Worker>,
    pub progress: (String, f32),
    pub log: Vec<(LogKind, String)>,
    pub describe: String,
    pub suggestions: Vec<(Suggestion, bool)>,
    pub cam: viewer::Camera,
    pub clip: viewer::Clip,
    pub show_lines: bool,
    pub color_quality: bool,
    pub bbox: (Vec3, Vec3),
    pub need_input_upload: bool,
    pub need_result_upload: bool,
    pub last_crinkle: Option<(usize, i32, bool, bool)>,
    pub active_patch: String,
    pub new_patch_name: String,
    pub new_patch_kind: PatchKind,
    pub probe: Option<Result<String, String>>,
    pub error: Option<String>,
    pub wake: bool,
    pub wall_treatment: u8,
    pub patch_visible: Vec<bool>,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        let rs = cc.wgpu_render_state.clone().expect("wgpu renderer");
        viewer::init(&rs);
        let info = rs.adapter.get_info();
        let gpu_info = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        cc.egui_ctx.set_global_style(style);
        let lang = match std::env::var("LANG").unwrap_or_default().to_lowercase() {
            l if l.starts_with("de") => Lang::De,
            _ => Lang::En,
        };
        let mut app = Self {
            rs,
            gpu_info,
            lang,
            expert: false,
            step: Step::Geometry,
            project: Project::default(),
            project_path: None,
            surface: None,
            image: None,
            cad_note: None,
            result: None,
            preview: None,
            show_result: false,
            worker: None,
            progress: (String::new(), 0.0),
            log: Vec::new(),
            describe: String::new(),
            suggestions: Vec::new(),
            cam: viewer::Camera::default(),
            clip: viewer::Clip::default(),
            show_lines: true,
            color_quality: false,
            bbox: (Vec3::ZERO, Vec3::ONE),
            need_input_upload: false,
            need_result_upload: false,
            last_crinkle: None,
            active_patch: "inlet".into(),
            new_patch_name: String::new(),
            new_patch_kind: PatchKind::Inlet,
            probe: None,
            error: None,
            wake: false,
            wall_treatment: 0,
            patch_visible: Vec::new(),
        };
        app.probe = Some(worker::probe());
        if let Some(arg) = std::env::args().nth(1) {
            let p = PathBuf::from(arg);
            app.open_any(&p);
        }
        app
    }

    pub fn t<'a>(&self, en: &'a str, de: &'a str) -> &'a str {
        if self.lang == Lang::De {
            de
        } else {
            en
        }
    }

    pub fn info(&mut self, m: impl Into<String>) {
        self.log.push((LogKind::Info, m.into()));
    }
    pub fn warn(&mut self, m: impl Into<String>) {
        self.log.push((LogKind::Warn, m.into()));
    }
    pub fn fail(&mut self, m: impl Into<String>) {
        let m = m.into();
        self.log.push((LogKind::Error, m.clone()));
        self.error = Some(m);
    }

    // ----- loading -----------------------------------------------------------

    pub fn open_any(&mut self, p: &Path) {
        let s = p.to_string_lossy().to_string();
        if s.ends_with(".fcm.toml") || s.ends_with(".toml") {
            self.open_project(p);
        } else {
            self.open_geometry(p);
        }
    }

    pub fn open_geometry(&mut self, p: &Path) {
        let mut proj = Project::default().with_input(&p.to_string_lossy());
        // keep the user's physics and output choices when switching geometry
        proj.physics = self.project.physics.clone();
        proj.export = self.project.export.clone();
        if proj.input.kind == InputKind::Image {
            proj.mesh.dimension = MeshDimension::Planar;
        } else if self.project.mesh.dimension != MeshDimension::Planar {
            proj.mesh = self.project.mesh.clone();
        }
        self.project = proj;
        self.project_path = None;
        self.reload_input();
        self.step = Step::Geometry;
    }

    pub fn open_project(&mut self, p: &Path) {
        match Project::load(p) {
            Ok(proj) => {
                self.project = proj;
                self.project_path = Some(p.to_path_buf());
                self.reload_input();
                self.info(format!("{} {}", self.lang.t("Opened project", "Projekt geöffnet:"), p.display()));
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
    }

    fn input_path(&self) -> PathBuf {
        self.project.resolve(self.project_path.as_deref(), &self.project.input.path)
    }

    pub fn reload_input(&mut self) {
        self.surface = None;
        self.image = None;
        self.cad_note = None;
        self.result = None;
        self.preview = None;
        self.show_result = false;
        self.suggestions.clear();
        viewer::clear_layers(&self.rs);
        let path = self.input_path();
        match self.project.input.kind {
            InputKind::Surface => match fcm_core::io::read_surface(&path) {
                Ok(mut raw) => {
                    raw.scale(self.project.input.scale);
                    let report_raw = raw.check();
                    let mut mesh = raw;
                    let mut repair_log = None;
                    if self.project.repair_enabled {
                        repair_log = Some(mesh.repair(&self.project.repair));
                    }
                    let report = mesh.check();
                    let patched = assign_patches(&mesh, &self.project.patches);
                    let (lo, hi) = mesh.bbox();
                    self.bbox = (lo.as_vec3(), hi.as_vec3());
                    self.cam.fit(self.bbox.0, self.bbox.1);
                    self.surface = Some(Surface { path: path.clone(), mesh, report_raw, report, repair_log, patched });
                    self.need_input_upload = true;
                    self.info(format!("{} {}", self.lang.t("Loaded", "Geladen:"), path.display()));
                }
                Err(e) => self.fail(format!("{e:#}")),
            },
            InputKind::Image => match image2d::load_rgb(&path) {
                Ok(rgb) => {
                    let labels = self.labels_for(&rgb);
                    let mut st = ImageState {
                        path: path.clone(),
                        rgb,
                        labels,
                        edited: false,
                        geom: None,
                        geom_err: None,
                        tex_img: None,
                        tex_lab: None,
                        dirty_tex: true,
                        tool: Tool::Select,
                        sel_label: 0,
                        brush: 6.0,
                        poly: Vec::new(),
                        sel_chain: None,
                        zoom: 1.0,
                        pan: egui::Vec2::ZERO,
                        overlay: 0.45,
                    };
                    imgedit::rebuild_geometry(&mut st, &self.project);
                    self.image = Some(st);
                    self.info(format!("{} {}", self.lang.t("Loaded", "Geladen:"), path.display()));
                }
                Err(e) => self.fail(format!("{e:#}")),
            },
            InputKind::Cad => {
                self.cad_note = Some(
                    self.lang.t(
                        "CAD geometry is read by Gmsh/OpenCASCADE when meshing. Set up physics and press Generate; the result appears here.",
                        "CAD-Geometrie wird beim Vernetzen von Gmsh/OpenCASCADE gelesen. Physik einstellen und Vernetzen drücken; das Ergebnis erscheint hier.",
                    )
                    .to_string(),
                );
                self.info(format!("{} {}", self.lang.t("CAD file", "CAD-Datei:"), path.display()));
            }
        }
    }

    pub fn labels_for(&self, rgb: &image::RgbImage) -> Labels {
        if let Some(lp) = &self.project.image.labels_path {
            if !lp.is_empty() {
                let p = self.project.resolve(self.project_path.as_deref(), lp);
                if let Ok(img) = image2d::load_rgb(&p) {
                    let mut s = self.project.image.clone();
                    s.mode = ImageMode::ColorRegions;
                    s.color_tolerance = 0;
                    return image2d::make_labels(&img, &s);
                }
            }
        }
        image2d::make_labels(rgb, &self.project.image)
    }

    /// Re-apply repair settings and patch rules to the loaded surface.
    pub fn refresh_surface(&mut self, rerepair: bool) {
        if rerepair {
            self.reload_input();
            return;
        }
        if let Some(s) = &mut self.surface {
            s.patched = assign_patches(&s.mesh, &self.project.patches);
            self.need_input_upload = true;
        }
    }

    pub fn upload_input(&mut self) {
        let Some(s) = &self.surface else { return };
        let by_patch = self.step != Step::Check;
        let tris = viewer::surface_tris(&s.mesh, |t| {
            if by_patch {
                viewer::palette(s.patched.triangle_patch[t] as usize)
            } else {
                viewer::palette(s.patched.segments[t] as usize + 1)
            }
        });
        let edges = viewer::surface_edges(&s.mesh, [0.12, 0.13, 0.16], 1_500_000);
        viewer::set_layer(&self.rs, "input", &tris, &edges);
        viewer::set_layer(&self.rs, "problems", &[], &viewer::problem_edges(&s.mesh));
        viewer::set_visible(&self.rs, "input", !self.show_result);
        viewer::set_visible(&self.rs, "problems", !self.show_result);
    }

    pub fn upload_result(&mut self) {
        let Some(p) = &self.preview else { return };
        let planar = p.meta.stats.dim == 2;
        if self.patch_visible.len() != p.meta.patches.len().max(p.meta.regions.len()) {
            // tunnel faces would hide the body: start with them switched off
            let n = p.meta.patches.len().max(p.meta.regions.len());
            self.patch_visible = (0..n)
                .map(|i| planar || !p.meta.patches.get(i).is_some_and(|q| matches!(q.kind, PatchKind::Farfield | PatchKind::Inlet | PatchKind::Outlet) && self.project.physics.domain == FlowDomain::External && self.project.input.kind != InputKind::Image))
                .collect();
        }
        let vis = self.patch_visible.clone();
        let mut p2 = Preview { meta: p.meta.clone(), points: Vec::new(), ..Default::default() };
        let keep: Vec<usize> = (0..p.tris.len()).filter(|&t| vis.get(p.tri_patch[t] as usize).copied().unwrap_or(true)).collect();
        p2.tris = keep.iter().map(|&t| p.tris[t]).collect();
        p2.tri_patch = keep.iter().map(|&t| p.tri_patch[t]).collect();
        let tris = viewer::preview_tris_with_points(&p.points, &p2, |id| viewer::palette(id as usize + if planar { 3 } else { 0 }));
        let edges = viewer::preview_edges(p, [0.1, 0.1, 0.12], 3_000_000);
        viewer::set_layer(&self.rs, "result", &tris, &edges);
        viewer::set_visible(&self.rs, "result", self.show_result);
        viewer::set_visible(&self.rs, "input", !self.show_result);
        viewer::set_visible(&self.rs, "problems", !self.show_result);
        self.last_crinkle = None;
    }

    fn update_crinkle(&mut self) {
        let Some(p) = &self.preview else { return };
        let key = (self.clip.axis, (self.clip.position * 1000.0) as i32, self.color_quality, self.clip.enabled && self.show_result);
        if self.last_crinkle == Some(key) {
            return;
        }
        self.last_crinkle = Some(key);
        if !(self.clip.enabled && self.show_result) || !p.meta.cells_included {
            viewer::set_layer(&self.rs, "cut", &[], &[]);
            return;
        }
        let (lo, hi) = viewer::preview_bbox(p);
        let pos = lo[self.clip.axis] + (hi[self.clip.axis] - lo[self.clip.axis]) * self.clip.position;
        let (t, l) = viewer::crinkle(p, self.clip.axis, pos, self.color_quality || p.meta.regions.len() <= 1);
        viewer::set_layer(&self.rs, "cut", &t, &l);
    }

    // ----- project file ------------------------------------------------------

    pub fn default_project_path(&self) -> PathBuf {
        let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
        let home = PathBuf::from(home);
        let docs = home.join("Documents");
        let base = if docs.exists() { docs } else { home };
        let name = if self.project.name.is_empty() { "case".to_string() } else { self.project.name.clone() };
        base.join("FreeCFD Mesher").join(&name).join(format!("{name}.{PROJECT_EXTENSION}"))
    }

    /// Save to the current project file (or the default location).
    pub fn save_project(&mut self) -> Option<PathBuf> {
        let path = self.project_path.clone().unwrap_or_else(|| self.default_project_path());
        self.save_project_as(&path)
    }

    pub fn save_project_as(&mut self, path: &Path) -> Option<PathBuf> {
        if let Some(dir) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                self.fail(format!("{}: {e}", dir.display()));
                return None;
            }
        }
        // keep the input reachable from the new location
        let abs_input = std::fs::canonicalize(self.input_path()).unwrap_or_else(|_| self.input_path());
        let mut p = self.project.clone();
        p.input.path = abs_input.to_string_lossy().to_string();
        if let Some(st) = &self.image {
            if st.edited {
                let stem = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.trim_end_matches(&format!(".{PROJECT_EXTENSION}")).to_string())
                    .unwrap_or_else(|| "case".into());
                let lp = path.with_file_name(format!("{stem}_labels.png"));
                if let Err(e) = st.labels.save_png(&lp) {
                    self.fail(format!("{e:#}"));
                    return None;
                }
                p.image.labels_path = Some(lp.file_name().unwrap().to_string_lossy().to_string());
            }
            p.image.colors = imgedit::color_roles(&st.labels);
        }
        match p.save(path) {
            Ok(()) => {
                self.project = p;
                self.project_path = Some(path.to_path_buf());
                self.info(format!("{} {}", self.lang.t("Saved", "Gespeichert:"), path.display()));
                Some(path.to_path_buf())
            }
            Err(e) => {
                self.fail(format!("{e:#}"));
                None
            }
        }
    }

    // ----- meshing -----------------------------------------------------------

    pub fn start_meshing(&mut self, ctx: &egui::Context) {
        if self.worker.as_ref().is_some_and(|w| !w.finished) {
            return;
        }
        if self.project.input.path.is_empty() {
            self.fail(self.lang.t("Open a geometry first.", "Zuerst eine Geometrie öffnen.").to_string());
            return;
        }
        let Some(path) = self.save_project() else { return };
        self.log.retain(|l| l.0 != LogKind::Info || !l.1.starts_with('['));
        self.progress = (self.lang.t("starting", "starte").into(), 0.0);
        match worker::Worker::start(&path, ctx.clone()) {
            Ok(w) => {
                self.worker = Some(w);
                self.step = Step::Run;
            }
            Err(e) => self.fail(format!("{}: {e}", worker::cli_path().display())),
        }
    }

    fn poll_worker(&mut self) {
        let Some(w) = &mut self.worker else { return };
        let msgs = w.poll();
        for m in msgs {
            match m {
                worker::Msg::Stage(n, f) => {
                    self.progress = (n.clone(), f);
                    self.info(format!("[{:>3.0}%] {n}", f * 100.0));
                }
                worker::Msg::Log(l) => self.info(l),
                worker::Msg::Warning(l) => self.warn(l),
                worker::Msg::Done(r) => {
                    self.progress = ("done".into(), 1.0);
                    if let Some(pp) = &r.preview {
                        match Preview::read(Path::new(pp)) {
                            Ok(p) => {
                                let (lo, hi) = viewer::preview_bbox(&p);
                                if self.surface.is_none() || p.meta.stats.dim == 2 {
                                    self.bbox = (lo, hi);
                                    self.cam.fit(lo, hi);
                                    if p.meta.stats.dim == 2 {
                                        self.cam.top_view();
                                    }
                                }
                                self.bbox = (self.bbox.0.min(lo), self.bbox.1.max(hi));
                                self.patch_visible.clear();
                                self.preview = Some(p);
                                self.show_result = true;
                                self.need_result_upload = true;
                            }
                            Err(e) => self.fail(format!("preview: {e:#}")),
                        }
                    }
                    self.info(format!(
                        "{} {:.1} s: {} {}",
                        self.lang.t("Mesh ready in", "Netz fertig in"),
                        r.seconds,
                        r.stats.cells,
                        self.lang.t("cells", "Zellen")
                    ));
                    self.result = Some(*r);
                    self.step = Step::Quality;
                }
                worker::Msg::Failed(e) => {
                    self.progress = ("failed".into(), 0.0);
                    self.fail(e);
                }
            }
        }
    }

    // ----- free text -----------------------------------------------------------

    pub fn intent_context(&self) -> intent::Context {
        let mut c = intent::Context { planar: self.project.input.kind == InputKind::Image, ..Default::default() };
        if let Some(s) = &self.surface {
            let (a, b) = s.mesh.bbox();
            c.bbox_min = Some(a.to_array());
            c.bbox_max = Some(b.to_array());
        }
        c
    }

    pub fn apply_suggestions(&mut self) {
        let ctx = self.intent_context();
        let chosen: Vec<Suggestion> = self.suggestions.iter().filter(|s| s.1).map(|s| s.0.clone()).collect();
        let n = chosen.len();
        for s in chosen {
            if let intent::Action::Note { de, en } = &s.action {
                let m = if self.lang == Lang::De { de.clone() } else { en.clone() };
                self.warn(m);
            }
            s.action.apply(&mut self.project, &ctx);
        }
        self.suggestions.clear();
        self.after_settings_change();
        self.info(format!("{n} {}", self.lang.t("settings applied", "Einstellungen übernommen")));
    }

    /// Recompute everything that depends on patches or image roles.
    pub fn after_settings_change(&mut self) {
        if self.surface.is_some() {
            self.refresh_surface(false);
        }
        if let Some(st) = &mut self.image {
            imgedit::apply_roles_from_project(st, &self.project);
            imgedit::rebuild_geometry(st, &self.project);
        }
    }

    // ----- UI ------------------------------------------------------------------

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button(self.lang.t("File", "Datei"), |ui| {
                if ui.button(self.lang.t("Open geometry / image...", "Geometrie / Bild öffnen...")).clicked() {
                    ui.close();
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter(
                            "Geometry",
                            &["stl", "obj", "ply", "3mf", "step", "stp", "iges", "igs", "brep", "png", "jpg", "jpeg", "bmp", "tif", "tiff"],
                        )
                        .pick_file()
                    {
                        self.open_geometry(&p);
                    }
                }
                if ui.button(self.lang.t("Open project...", "Projekt öffnen...")).clicked() {
                    ui.close();
                    if let Some(p) = rfd::FileDialog::new().add_filter("FreeCFD Mesher", &["toml"]).pick_file() {
                        self.open_project(&p);
                    }
                }
                ui.separator();
                if ui.button(self.lang.t("Save project", "Projekt speichern")).clicked() {
                    ui.close();
                    self.save_project();
                }
                if ui.button(self.lang.t("Save project as...", "Projekt speichern unter...")).clicked() {
                    ui.close();
                    let name = format!("{}.{PROJECT_EXTENSION}", self.project.name);
                    if let Some(p) = rfd::FileDialog::new().set_file_name(&name).save_file() {
                        self.save_project_as(&p);
                    }
                }
                ui.separator();
                if ui.button(self.lang.t("Quit", "Beenden")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button(self.lang.t("View", "Ansicht"), |ui| {
                if ui.button(self.lang.t("Fit view", "Alles zeigen")).clicked() {
                    self.cam.fit(self.bbox.0, self.bbox.1);
                    ui.close();
                }
                if ui.button(self.lang.t("Top view", "Draufsicht")).clicked() {
                    self.cam.top_view();
                    ui.close();
                }
                ui.checkbox(&mut self.show_lines, self.lang.t("Mesh lines", "Netzlinien"));
            });
            ui.menu_button(self.lang.t("Language", "Sprache"), |ui| {
                ui.radio_value(&mut self.lang, Lang::De, "Deutsch");
                ui.radio_value(&mut self.lang, Lang::En, "English");
            });
            ui.menu_button(self.lang.t("Help", "Hilfe"), |ui| {
                ui.label(format!("FreeCFD Mesher {}", fcm_core::VERSION));
                ui.label(egui::RichText::new(self.lang.t(ALPHA_NOTE_EN, ALPHA_NOTE_DE)).color(egui::Color32::from_rgb(255, 150, 60)));
                ui.label(self.lang.t("Free software under GPL-3.0-or-later.", "Freie Software unter GPL-3.0-or-later."));
                ui.label(self.lang.t("Meshing kernel: Gmsh (gmsh.info)", "Vernetzungskern: Gmsh (gmsh.info)"));
                ui.hyperlink_to("github.com/dzky23/freecfd-mesher", "https://github.com/dzky23/freecfd-mesher");
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = self.lang.t("Expert mode", "Expertenmodus");
                ui.toggle_value(&mut self.expert, label);
                let alpha = egui::RichText::new("ALPHA").small().strong().color(egui::Color32::from_rgb(255, 150, 60));
                ui.label(alpha).on_hover_text(self.lang.t(ALPHA_NOTE_EN, ALPHA_NOTE_DE));
                ui.label(egui::RichText::new(&self.project.name).strong());
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match &self.probe {
                Some(Ok(s)) => ui.label(egui::RichText::new(format!("• {s}")).color(egui::Color32::from_rgb(110, 190, 110)).small()),
                Some(Err(e)) => ui
                    .label(egui::RichText::new(format!("• {}: {e}", self.lang.t("Mesher not found", "Vernetzer nicht gefunden"))).color(egui::Color32::from_rgb(230, 110, 90)).small()),
                None => ui.label(""),
            };
            ui.separator();
            ui.label(egui::RichText::new(format!("GPU: {}", self.gpu_info)).small());
            if let Some(w) = &self.worker {
                if !w.finished {
                    ui.separator();
                    ui.add(egui::ProgressBar::new(self.progress.1).desired_width(180.0).text(self.progress.0.clone()));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_worker();
        // drag & drop
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.first() {
            self.open_any(p);
        }
        if self.need_input_upload {
            self.need_input_upload = false;
            self.upload_input();
        }
        if self.need_result_upload {
            self.need_result_upload = false;
            self.upload_result();
        }
        self.update_crinkle();

        egui::Panel::top("menu").show(ui, |ui| self.menu(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("wizard").resizable(true).default_size(390.0).size_range(300.0..=640.0).show(ui, |ui| {
            wizard::left_panel(self, ui);
        });
        if self.expert {
            egui::Panel::right("expert").resizable(true).default_size(340.0).show(ui, |ui| {
                wizard::expert_panel(self, ui);
            });
        }
        egui::Panel::bottom("log").resizable(true).default_size(120.0).show(ui, |ui| {
            wizard::log_panel(self, ui);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let image_mode = self.image.is_some() && !self.show_result;
            if image_mode {
                imgedit::show(self, ui);
            } else {
                wizard::view_toolbar(self, ui);
                let resp = viewer::show(ui, &mut self.cam, &self.clip, self.bbox, self.show_lines);
                if let Some((o, d)) = resp.clicked_ray {
                    wizard::on_pick(self, o, d);
                }
                if self.surface.is_none() && self.preview.is_none() {
                    let msg = self.cad_note.clone().unwrap_or_else(|| {
                        self.lang.t(
                            "Open or drop an STL, OBJ, PLY, 3MF, STEP/IGES file or an image to start.",
                            "Zum Start eine STL-, OBJ-, PLY-, 3MF-, STEP/IGES-Datei oder ein Bild öffnen oder hierher ziehen.",
                        )
                        .to_string()
                    });
                    let rect = ui.min_rect();
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        msg,
                        egui::FontId::proportional(16.0),
                        egui::Color32::from_gray(200),
                    );
                }
            }
        });
        if let Some(e) = self.error.clone() {
            let mut open = true;
            egui::Window::new(self.lang.t("Problem", "Problem")).collapsible(false).resizable(true).open(&mut open).show(&ctx, |ui| {
                ui.label(e);
            });
            if !open {
                self.error = None;
            }
        }
    }
}

fn main() -> eframe::Result {
    env_logger::init();
    let icon = image::load_from_memory(include_bytes!("../assets/icon.png")).ok().map(|img| {
        let img = img.to_rgba8();
        let (w, h) = img.dimensions();
        egui::IconData { rgba: img.into_raw(), width: w, height: h }
    });
    let mut viewport = egui::ViewportBuilder::default().with_inner_size([1400.0, 880.0]).with_title(format!("FreeCFD Mesher {} – alpha for testers", fcm_core::VERSION)).with_drag_and_drop(true);
    if let Some(i) = icon {
        viewport = viewport.with_icon(std::sync::Arc::new(i));
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        depth_buffer: 32,
        multisampling: viewer::MSAA as u16,
        ..Default::default()
    };
    eframe::run_native("FreeCFD Mesher", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
