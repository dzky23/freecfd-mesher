//! Rule-based understanding of free-text setup descriptions (German and
//! English). The parser only proposes settings; the user confirms each one in
//! the wizard. A later LLM backend can implement [`IntentBackend`] and return
//! the same suggestions.

use crate::project::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Application { value: Application },
    Domain { value: FlowDomain },
    FlowDirection { value: Axis },
    PatchSide { name: String, kind: PatchKind, side: Side },
    Velocity { value: f64 },
    Length { value: f64 },
    Reynolds { value: f64 },
    YPlus { value: f64 },
    Viscosity { value: f64, fluid: String },
    BoundaryLayer { enabled: bool },
    SizeSurface { value: f64 },
    SizeFactor { factor: f64 },
    Element2D { value: Element2D },
    Element3D { value: Element3D },
    Order { value: u32 },
    SolidRegion { enabled: bool },
    /// refine near one side of the body (leading/trailing edge, wake)
    RefineBodySide { side: Side, fraction: f64, wake: bool },
    ImageObjectRole { role: RegionRole },
    ImageBackgroundRole { role: RegionRole },
    ImageWidth { value: f64 },
    ImageMode { value: ImageMode },
    Export { format: ExportFormat },
    /// recognised but not supported yet; shown as a note
    Note { de: String, en: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    pub action: Action,
    /// the part of the text it came from
    pub source: String,
    pub de: String,
    pub en: String,
}

/// What a suggestion may need to know about the current model.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub bbox_min: Option<[f64; 3]>,
    pub bbox_max: Option<[f64; 3]>,
    pub planar: bool,
}

/// Interface for text understanding backends (rule-based now, LLM later).
pub trait IntentBackend {
    fn name(&self) -> &str;
    fn suggest(&self, text: &str, ctx: &Context) -> Vec<Suggestion>;
}

pub struct RuleBased;

impl IntentBackend for RuleBased {
    fn name(&self) -> &str {
        "rules"
    }
    fn suggest(&self, text: &str, ctx: &Context) -> Vec<Suggestion> {
        suggest(text, ctx)
    }
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
        .replace(['(', ')', '"', '\''], " ")
}

fn has(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| contains_word(s, w))
}

/// Word-boundary aware search (multi-word phrases allowed).
fn contains_word(s: &str, w: &str) -> bool {
    let bytes = s.as_bytes();
    let mut start = 0;
    while let Some(pos) = s[start..].find(w) {
        let i = start + pos;
        let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let j = i + w.len();
        // allow German/English inflection suffixes after the stem
        let after_ok = j >= bytes.len() || !bytes[j].is_ascii_alphanumeric() || w.len() >= 5;
        if before_ok && after_ok {
            return true;
        }
        start = i + 1;
        if start >= s.len() {
            break;
        }
    }
    false
}

/// Numbers in a clause with an optional unit right after them.
fn numbers(s: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let starts = c.is_ascii_digit() || (c == '.' && chars.get(i + 1).map_or(false, |d| d.is_ascii_digit()));
        let prev_alpha = i > 0 && (chars[i - 1].is_ascii_alphabetic() && chars[i - 1] != 'e');
        if starts && !prev_alpha {
            let mut j = i;
            let mut num = String::new();
            while j < chars.len() {
                let d = chars[j];
                if d.is_ascii_digit() || d == '.' {
                    num.push(d);
                } else if d == ',' && chars.get(j + 1).map_or(false, |n| n.is_ascii_digit()) {
                    num.push('.'); // German decimal comma
                } else if (d == 'e' || d == 'E')
                    && chars.get(j + 1).map_or(false, |n| n.is_ascii_digit() || *n == '-' || *n == '+')
                {
                    num.push('e');
                    if let Some(&sg) = chars.get(j + 1) {
                        if sg == '-' || sg == '+' {
                            num.push(sg);
                            j += 1;
                        }
                    }
                } else if d == '^' && num.ends_with("10") {
                    // 10^6
                    num.truncate(num.len() - 2);
                    if num.is_empty() {
                        num.push('1');
                    }
                    num.push('e');
                } else {
                    break;
                }
                j += 1;
            }
            // unit
            let rest: String = chars[j..].iter().collect::<String>();
            let rest = rest.trim_start();
            let unit = ["m/s", "km/h", "mm", "cm", "m", "%"]
                .iter()
                .find(|u| {
                    rest.starts_with(**u)
                        && rest[u.len()..].chars().next().map_or(true, |c| !c.is_ascii_alphanumeric() || **u == "m/s")
                })
                .map(|u| u.to_string())
                .unwrap_or_default();
            if let Ok(v) = num.trim_end_matches('.').parse::<f64>() {
                out.push((v, unit));
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn to_m(v: f64, unit: &str) -> f64 {
    match unit {
        "mm" => v * 1e-3,
        "cm" => v * 1e-2,
        _ => v,
    }
}

fn side_in(s: &str, planar: bool) -> Option<Side> {
    if has(s, &["links", "linken", "left", "west", "xmin", "x-min", "-x"]) {
        return Some(Side::XMin);
    }
    if has(s, &["rechts", "rechten", "right", "east", "xmax", "x-max", "+x"]) {
        return Some(Side::XMax);
    }
    if has(s, &["oben", "oberen", "top", "upper", "decke", "ceiling"]) {
        return Some(if planar { Side::YMax } else { Side::ZMax });
    }
    if has(s, &["unten", "unteren", "bottom", "lower", "boden", "floor", "ground"]) {
        return Some(if planar { Side::YMin } else { Side::ZMin });
    }
    if has(s, &["vorne", "vorderen", "front"]) {
        return Some(Side::YMin);
    }
    if has(s, &["hinten", "hinteren", "back", "rear"]) {
        return Some(Side::YMax);
    }
    None
}

fn sugg(action: Action, source: &str, de: impl Into<String>, en: impl Into<String>) -> Suggestion {
    Suggestion { action, source: source.trim().to_string(), de: de.into(), en: en.into() }
}

/// Split into clauses at sentence ends and ", " without breaking decimals.
fn clauses(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for i in 0..chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let sep = match c {
            ';' | '\n' | '!' | '?' => true,
            '.' | ',' => next.map_or(true, |n| n.is_whitespace()),
            _ => false,
        };
        if sep {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Parse a description into suggestions.
pub fn suggest(text: &str, ctx: &Context) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    let norm = normalize(text);
    for clause in clauses(&norm).iter().flat_map(|c| c.split(" und ").collect::<Vec<_>>()) {
        let c = clause.trim();
        if c.is_empty() {
            continue;
        }
        parse_clause(c, ctx, &mut out);
    }
    // de-duplicate identical actions, keep the last occurrence
    let mut seen: Vec<Suggestion> = Vec::new();
    for s in out.into_iter().rev() {
        if !seen.iter().any(|x| std::mem::discriminant(&x.action) == std::mem::discriminant(&s.action) && same_target(&x.action, &s.action)) {
            seen.push(s);
        }
    }
    seen.reverse();
    seen
}

fn same_target(a: &Action, b: &Action) -> bool {
    match (a, b) {
        (Action::PatchSide { side: s1, .. }, Action::PatchSide { side: s2, .. }) => s1 == s2,
        (Action::Export { format: f1 }, Action::Export { format: f2 }) => f1 == f2,
        (Action::RefineBodySide { side: s1, wake: w1, .. }, Action::RefineBodySide { side: s2, wake: w2, .. }) => {
            s1 == s2 && w1 == w2
        }
        (Action::Note { en: e1, .. }, Action::Note { en: e2, .. }) => e1 == e2,
        _ => true,
    }
}

fn parse_clause(c: &str, ctx: &Context, out: &mut Vec<Suggestion>) {
    let planar = ctx.planar;
    // application
    if has(c, &["multiphysik", "multiphysics", "waermeuebergang", "konjugiert", "conjugate", "cht", "fsi", "fluid-struktur", "fluid-structure", "heat transfer"]) {
        out.push(sugg(Action::Application { value: Application::Multiphysics }, c, "Anwendung: Multiphysik", "Application: multiphysics"));
        out.push(sugg(
            Action::SolidRegion { enabled: true },
            c,
            "Festkörper mitvernetzen, konformes Interface zum Fluid",
            "Also mesh the solid, conformal interface to the fluid",
        ));
    } else if has(c, &["fem", "festigkeit", "spannung", "spannungen", "struktur", "structural", "stress", "verformung", "deformation", "modal"]) {
        out.push(sugg(Action::Application { value: Application::Fem }, c, "Anwendung: FEM", "Application: FEM"));
    } else if has(c, &["cfd", "stroemung", "flow", "aerodynamik", "aerodynamic", "umstroemt", "durchstroemt"]) {
        out.push(sugg(Action::Application { value: Application::Cfd }, c, "Anwendung: CFD", "Application: CFD"));
    }

    // domain
    if has(c, &["umstroemung", "umstroemt", "aussen", "external", "around", "windkanal", "wind tunnel", "um das", "um den", "um die", "freistroemung"]) {
        out.push(sugg(Action::Domain { value: FlowDomain::External }, c, "Strömung außen: virtueller Windkanal um das Bauteil", "External flow: virtual wind tunnel around the part"));
    } else if has(c, &["durchstroemung", "durchstroemt", "innen", "inside", "internal", "rohr", "pipe", "kanal", "channel", "duct", "leitung"]) && !planar {
        out.push(sugg(Action::Domain { value: FlowDomain::Internal }, c, "Strömung innen: die Oberfläche umschließt das Fluid", "Internal flow: the surface encloses the fluid"));
    }

    // flow direction "von links nach rechts"
    if has(c, &["von links nach rechts", "left to right"]) {
        out.push(sugg(Action::FlowDirection { value: Axis::PlusX }, c, "Strömungsrichtung +x", "Flow direction +x"));
    } else if has(c, &["von rechts nach links", "right to left"]) {
        out.push(sugg(Action::FlowDirection { value: Axis::MinusX }, c, "Strömungsrichtung -x", "Flow direction -x"));
    } else if has(c, &["von unten nach oben", "bottom to top"]) {
        let a = if planar { Axis::PlusY } else { Axis::PlusZ };
        out.push(sugg(Action::FlowDirection { value: a }, c, "Strömung von unten nach oben", "Flow from bottom to top"));
    }

    // patches with a side
    let patch_words: [(&[&str], &str, PatchKind, &str, &str); 5] = [
        (&["einlass", "einlauf", "eintritt", "zulauf", "inlet", "inflow", "einstroem"], "inlet", PatchKind::Inlet, "Einlass", "inlet"),
        (&["auslass", "auslauf", "austritt", "ablauf", "outlet", "outflow", "ausstroem"], "outlet", PatchKind::Outlet, "Auslass", "outlet"),
        (&["symmetrie", "symmetry"], "symmetry", PatchKind::Symmetry, "Symmetrie", "symmetry"),
        (&["fernfeld", "farfield", "far field"], "farfield", PatchKind::Farfield, "Fernfeld", "far field"),
        (&["wand", "waende", "wall", "walls"], "wall", PatchKind::Wall, "Wand", "wall"),
    ];
    for (words, name, kind, de, en) in patch_words {
        if has(c, words) {
            if let Some(side) = side_in(c, planar) {
                let n = if kind == PatchKind::Wall { format!("wall_{}", side.as_str()) } else { name.to_string() };
                out.push(sugg(
                    Action::PatchSide { name: n, kind, side },
                    c,
                    format!("{de} auf der Seite {}", side_de(side, planar)),
                    format!("{en} on the {} side", side_en(side, planar)),
                ));
                break;
            }
        }
    }

    // fluid
    if has(c, &["luft", "air"]) {
        out.push(sugg(Action::Viscosity { value: 1.5e-5, fluid: "air".into() }, c, "Fluid Luft (ν = 1,5e-5 m²/s)", "Fluid air (ν = 1.5e-5 m²/s)"));
    } else if has(c, &["wasser", "water"]) {
        out.push(sugg(Action::Viscosity { value: 1.0e-6, fluid: "water".into() }, c, "Fluid Wasser (ν = 1,0e-6 m²/s)", "Fluid water (ν = 1.0e-6 m²/s)"));
    }

    let nums = numbers(c);
    // y+
    if has(c, &["y+", "yplus", "y plus"]) || c.contains("y+") {
        if let Some((v, _)) = nums.iter().find(|(v, u)| u.is_empty() && *v > 0.0 && *v < 1000.0) {
            out.push(sugg(Action::YPlus { value: *v }, c, format!("Ziel-y+ = {v}"), format!("target y+ = {v}")));
            out.push(sugg(Action::BoundaryLayer { enabled: true }, c, "Grenzschicht-Prismen an Wänden", "Prism boundary layers at walls"));
        }
    }
    // Reynolds
    if has(c, &["reynolds", "reynoldszahl", "re"]) || c.contains("re=") {
        if let Some((v, _)) = nums.iter().find(|(v, u)| u.is_empty() && *v >= 1.0) {
            out.push(sugg(Action::Reynolds { value: *v }, c, format!("Reynoldszahl {v:e}"), format!("Reynolds number {v:e}")));
        }
    }
    // velocity
    for (v, u) in &nums {
        if u == "m/s" || u == "km/h" {
            let ms = if u == "km/h" { v / 3.6 } else { *v };
            out.push(sugg(Action::Velocity { value: ms }, c, format!("Geschwindigkeit {ms:.3} m/s"), format!("velocity {ms:.3} m/s")));
        }
    }
    // length
    if has(c, &["laenge", "length", "sehne", "chord", "lang", "long", "durchmesser", "diameter"]) {
        if let Some((v, u)) = nums.iter().find(|(_, u)| ["m", "mm", "cm"].contains(&u.as_str())) {
            let m = to_m(*v, u);
            out.push(sugg(Action::Length { value: m }, c, format!("Bezugslänge {m} m"), format!("reference length {m} m")));
        }
    }
    // element size
    if has(c, &["elementgroesse", "element size", "netzweite", "zellgroesse", "cell size", "mesh size", "groesse", "aufloesung"]) {
        if let Some((v, u)) = nums.iter().find(|(_, u)| ["m", "mm", "cm"].contains(&u.as_str())) {
            let m = to_m(*v, u);
            out.push(sugg(Action::SizeSurface { value: m }, c, format!("Elementgröße an der Oberfläche {m} m"), format!("surface element size {m} m")));
        }
    }
    // image width
    if planar && has(c, &["breit", "breite", "width", "wide", "bildbreite"]) {
        if let Some((v, u)) = nums.iter().find(|(_, u)| ["m", "mm", "cm"].contains(&u.as_str())) {
            let m = to_m(*v, u);
            out.push(sugg(Action::ImageWidth { value: m }, c, format!("Bildbreite entspricht {m} m"), format!("image width is {m} m")));
        }
    }

    // boundary layer
    if has(c, &["keine grenzschicht", "ohne grenzschicht", "no boundary layer", "without boundary layer"]) {
        out.push(sugg(Action::BoundaryLayer { enabled: false }, c, "Keine Grenzschicht", "No boundary layer"));
    } else if has(c, &["grenzschicht", "boundary layer", "prismen", "prism layer", "inflation", "wandnah", "near-wall"]) {
        out.push(sugg(Action::BoundaryLayer { enabled: true }, c, "Grenzschicht-Prismen an Wänden", "Prism boundary layers at walls"));
    }

    // elements
    if has(c, &["hex-dominant", "hexdominant", "hex dominant"]) {
        out.push(sugg(Action::Element3D { value: Element3D::HexDominant }, c, "Hex-dominantes Volumennetz (experimentell)", "Hex-dominant volume mesh (experimental)"));
    } else if has(c, &["hexaeder", "hexa", "hex", "hexahedra"]) && !planar {
        out.push(sugg(Action::Element3D { value: Element3D::HexSubdivision }, c, "Reines Hex-Netz durch Unterteilung", "All-hex mesh by subdivision"));
    } else if has(c, &["tetraeder", "tetra", "tet", "tets"]) {
        out.push(sugg(Action::Element3D { value: Element3D::Tetra }, c, "Tetraeder-Netz", "Tetrahedral mesh"));
    }
    if has(c, &["quad", "quads", "viereck", "vierecke", "quadrilateral", "rechteck"]) {
        out.push(sugg(Action::Element2D { value: Element2D::Quad }, c, "Vierecke statt Dreiecke (2D/Oberfläche)", "Quads instead of triangles (2D/surface)"));
    }
    if has(c, &["zweiter ordnung", "2. ordnung", "second order", "2nd order", "quadratisch", "quadratic", "tet10"]) {
        out.push(sugg(Action::Order { value: 2 }, c, "Elemente 2. Ordnung (z.B. Tet10)", "Second-order elements (e.g. Tet10)"));
    }

    // global fineness
    if has(c, &["sehr fein", "very fine"]) {
        out.push(sugg(Action::SizeFactor { factor: 0.35 }, c, "Netz deutlich feiner", "Much finer mesh"));
    } else if has(c, &["feines netz", "fine mesh", "fein vernetzt", "feiner vernetzen", "insgesamt feiner"]) {
        out.push(sugg(Action::SizeFactor { factor: 0.6 }, c, "Netz feiner", "Finer mesh"));
    } else if has(c, &["grob", "grobes netz", "coarse", "schnell testen", "quick test"]) {
        out.push(sugg(Action::SizeFactor { factor: 1.8 }, c, "Netz gröber (schneller)", "Coarser mesh (faster)"));
    }

    // local refinement
    let refine = has(c, &["feiner", "verfeiner", "refine", "finer", "aufloesen", "resolve"]);
    if refine || has(c, &["nachlauf", "wake"]) {
        if has(c, &["hinterkante", "trailing edge", "abloesung"]) {
            out.push(sugg(Action::RefineBodySide { side: Side::XMax, fraction: 0.15, wake: false }, c, "Feiner an der Hinterkante", "Finer at the trailing edge"));
        }
        if has(c, &["vorderkante", "leading edge", "staupunkt", "stagnation"]) {
            out.push(sugg(Action::RefineBodySide { side: Side::XMin, fraction: 0.15, wake: false }, c, "Feiner an der Vorderkante", "Finer at the leading edge"));
        }
        if has(c, &["nachlauf", "wake"]) {
            out.push(sugg(Action::RefineBodySide { side: Side::XMax, fraction: 1.5, wake: true }, c, "Verfeinerung im Nachlauf", "Refinement in the wake"));
        }
    }

    // image roles
    if planar && has(c, &["farbcodiert", "farben", "farbe", "farbig", "color-coded", "colour-coded", "colors", "colours", "color", "maske", "masken", "mask"]) {
        out.push(sugg(Action::ImageMode { value: ImageMode::ColorRegions }, c, "Jede Farbe ist eine eigene Region", "Every colour is its own region"));
    }
    if planar {
        let obj = has(c, &["objekt", "object", "koerper", "body", "hindernis", "obstacle", "schwarz", "dunkel", "dark", "black", "profil", "zylinder"]);
        let bg = has(c, &["hintergrund", "background", "weiss", "hell", "white", "light", "umgebung"]);
        let role = if has(c, &["fluid", "luft", "wasser", "stroemungsgebiet"]) {
            Some(RegionRole::Fluid)
        } else if has(c, &["solid", "fest", "festkoerper", "material", "stahl", "steel", "aluminium", "aluminum"]) {
            Some(RegionRole::Solid)
        } else if has(c, &["ignorieren", "ignore", "loch", "hole", "nicht vernetzen", "not meshed", "aussparen"]) {
            Some(RegionRole::Ignore)
        } else {
            None
        };
        if let Some(r) = role {
            let rn = |r: RegionRole| match r {
                RegionRole::Fluid => ("Fluid", "fluid"),
                RegionRole::Solid => ("Festkörper", "solid"),
                RegionRole::Ignore => ("nicht vernetzt", "not meshed"),
            };
            if obj && !bg {
                out.push(sugg(Action::ImageObjectRole { role: r }, c, format!("Objekt (dunkel): {}", rn(r).0), format!("object (dark): {}", rn(r).1)));
            } else if bg && !obj {
                out.push(sugg(Action::ImageBackgroundRole { role: r }, c, format!("Hintergrund (hell): {}", rn(r).0), format!("background (light): {}", rn(r).1)));
            }
        }
    }

    // exports
    let fmts: [(&[&str], ExportFormat, &str); 8] = [
        (&["openfoam", "foam"], ExportFormat::OpenFoam, "OpenFOAM"),
        (&["su2"], ExportFormat::Su2, "SU2"),
        (&["cgns"], ExportFormat::Cgns, "CGNS"),
        (&["calculix", "abaqus", "ccx"], ExportFormat::Inp, "CalculiX/Abaqus"),
        (&["nastran", "bdf"], ExportFormat::Bdf, "Nastran"),
        (&["code_aster", "code aster", "salome", "med"], ExportFormat::Med, "MED"),
        (&["paraview", "vtk", "vtu"], ExportFormat::Vtu, "VTU"),
        (&["gmsh"], ExportFormat::Msh, "Gmsh"),
    ];
    for (words, f, label) in fmts {
        if has(c, words) {
            out.push(sugg(Action::Export { format: f }, c, format!("Export nach {label}"), format!("Export to {label}")));
        }
    }
    if has(c, &["fluent", "ansys"]) {
        out.push(sugg(
            Action::Note { de: "Fluent-Export kommt in Phase 2; bis dahin CGNS verwenden (Fluent liest CGNS).".into(), en: "Fluent export arrives in phase 2; use CGNS meanwhile (Fluent reads CGNS).".into() },
            c,
            "Hinweis Fluent",
            "Note on Fluent",
        ));
        out.push(sugg(Action::Export { format: ExportFormat::Cgns }, c, "Export nach CGNS (für Fluent)", "Export to CGNS (for Fluent)"));
    }
    if has(c, &["elmer"]) {
        out.push(sugg(
            Action::Note { de: "Elmer-Export kommt in Phase 2; bis dahin .msh mit ElmerGrid umwandeln.".into(), en: "Elmer export arrives in phase 2; convert .msh with ElmerGrid meanwhile.".into() },
            c,
            "Hinweis Elmer",
            "Note on Elmer",
        ));
        out.push(sugg(Action::Export { format: ExportFormat::Msh }, c, "Export nach Gmsh .msh (für ElmerGrid)", "Export to Gmsh .msh (for ElmerGrid)"));
    }
}

fn side_de(s: Side, planar: bool) -> &'static str {
    match s {
        Side::XMin => "links (x min)",
        Side::XMax => "rechts (x max)",
        Side::YMin if planar => "unten (y min)",
        Side::YMax if planar => "oben (y max)",
        Side::YMin => "vorne (y min)",
        Side::YMax => "hinten (y max)",
        Side::ZMin => "unten (z min)",
        Side::ZMax => "oben (z max)",
    }
}

fn side_en(s: Side, planar: bool) -> &'static str {
    match s {
        Side::XMin => "left (x min)",
        Side::XMax => "right (x max)",
        Side::YMin if planar => "bottom (y min)",
        Side::YMax if planar => "top (y max)",
        Side::YMin => "front (y min)",
        Side::YMax => "back (y max)",
        Side::ZMin => "bottom (z min)",
        Side::ZMax => "top (z max)",
    }
}

impl Action {
    /// Apply the suggestion to a project.
    pub fn apply(&self, p: &mut Project, ctx: &Context) {
        match self {
            Action::Application { value } => {
                p.physics.application = *value;
                if *value == Application::Fem {
                    p.physics.domain = FlowDomain::Internal;
                    p.mesh.boundary_layer.enabled = false;
                }
            }
            Action::Domain { value } => p.physics.domain = *value,
            Action::FlowDirection { value } => p.physics.flow_direction = *value,
            Action::PatchSide { name, kind, side } => {
                p.patches.rules.retain(|r| !(r.select == Selector::Side { side: *side }));
                p.patches.rules.push(PatchRule { name: name.clone(), kind: *kind, select: Selector::Side { side: *side } });
            }
            Action::Velocity { value } => p.physics.flow.velocity = *value,
            Action::Length { value } => p.physics.flow.length = *value,
            Action::Reynolds { value } => {
                // keep viscosity and length, adapt velocity
                let l = if p.physics.flow.length > 0.0 {
                    p.physics.flow.length
                } else {
                    match (ctx.bbox_min, ctx.bbox_max) {
                        (Some(a), Some(b)) => (0..3).map(|i| b[i] - a[i]).fold(0.0, f64::max),
                        _ => 1.0,
                    }
                };
                p.physics.flow.velocity = value * p.physics.flow.nu / l.max(1e-300);
            }
            Action::YPlus { value } => p.physics.flow.yplus = *value,
            Action::Viscosity { value, .. } => p.physics.flow.nu = *value,
            Action::BoundaryLayer { enabled } => p.mesh.boundary_layer.enabled = *enabled,
            Action::SizeSurface { value } => p.mesh.size_surface = *value,
            Action::SizeFactor { factor } => {
                let d = match (ctx.bbox_min, ctx.bbox_max) {
                    (Some(a), Some(b)) => (0..3).map(|i| (b[i] - a[i]).powi(2)).sum::<f64>().sqrt(),
                    _ => 1.0,
                };
                let base = if p.mesh.size_surface > 0.0 { p.mesh.size_surface } else { d / 50.0 };
                p.mesh.size_surface = base * factor;
            }
            Action::Element2D { value } => p.mesh.element_2d = *value,
            Action::Element3D { value } => p.mesh.element_3d = *value,
            Action::Order { value } => p.mesh.order = *value,
            Action::SolidRegion { enabled } => p.physics.solid_region = *enabled,
            Action::RefineBodySide { side, fraction, wake } => {
                if let (Some(a), Some(b)) = (ctx.bbox_min, ctx.bbox_max) {
                    let ax = side.axis();
                    let ext = b[ax] - a[ax];
                    let mut lo = a;
                    let mut hi = b;
                    let pad: Vec<f64> = (0..3).map(|i| 0.05 * (b[i] - a[i]).max(ext * 0.1)).collect();
                    for i in 0..3 {
                        lo[i] -= pad[i];
                        hi[i] += pad[i];
                    }
                    if *wake {
                        if side.sign() > 0.0 {
                            lo[ax] = b[ax];
                            hi[ax] = b[ax] + fraction * ext;
                        } else {
                            hi[ax] = a[ax];
                            lo[ax] = a[ax] - fraction * ext;
                        }
                    } else if side.sign() > 0.0 {
                        lo[ax] = b[ax] - fraction * ext;
                    } else {
                        hi[ax] = a[ax] + fraction * ext;
                    }
                    let d = (0..3).map(|i| (b[i] - a[i]).powi(2)).sum::<f64>().sqrt();
                    let base = if p.mesh.size_surface > 0.0 { p.mesh.size_surface } else { d / 50.0 };
                    let size = if *wake { base * 1.5 } else { base * 0.4 };
                    p.mesh.refinements.push(Refinement::Box { min: lo, max: hi, size });
                }
            }
            Action::ImageObjectRole { role } => p.image.object_role = *role,
            Action::ImageBackgroundRole { role } => p.image.background_role = *role,
            Action::ImageWidth { value } => p.image.width = *value,
            Action::ImageMode { value } => p.image.mode = *value,
            Action::Export { format } => {
                if !p.export.formats.contains(format) {
                    p.export.formats.push(*format);
                }
            }
            Action::Note { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(text: &str, planar: bool) -> Vec<Action> {
        suggest(text, &Context { planar, ..Default::default() }).into_iter().map(|s| s.action).collect()
    }

    #[test]
    fn german_pipe() {
        let a = actions("Der Kanal innen ist Fluid, Einlass links und Auslass rechts. Wasser mit 2 m/s, y+ 1, für OpenFOAM.", false);
        assert!(a.contains(&Action::Domain { value: FlowDomain::Internal }), "{a:?}");
        assert!(a.contains(&Action::PatchSide { name: "inlet".into(), kind: PatchKind::Inlet, side: Side::XMin }));
        assert!(a.contains(&Action::PatchSide { name: "outlet".into(), kind: PatchKind::Outlet, side: Side::XMax }));
        assert!(a.contains(&Action::Velocity { value: 2.0 }));
        assert!(a.contains(&Action::YPlus { value: 1.0 }));
        assert!(a.contains(&Action::BoundaryLayer { enabled: true }));
        assert!(a.contains(&Action::Export { format: ExportFormat::OpenFoam }));
        assert!(a.iter().any(|x| matches!(x, Action::Viscosity { fluid, .. } if fluid == "water")));
    }

    #[test]
    fn english_wing() {
        let a = actions("External flow around the wing at 36 km/h, chord 0.5 m, refine the trailing edge and the wake. Export SU2 and CGNS.", false);
        assert!(a.contains(&Action::Domain { value: FlowDomain::External }));
        assert!(a.contains(&Action::Velocity { value: 10.0 }));
        assert!(a.contains(&Action::Length { value: 0.5 }));
        assert!(a.iter().any(|x| matches!(x, Action::RefineBodySide { wake: false, .. })));
        assert!(a.iter().any(|x| matches!(x, Action::RefineBodySide { wake: true, .. })));
        assert!(a.contains(&Action::Export { format: ExportFormat::Su2 }));
        assert!(a.contains(&Action::Export { format: ExportFormat::Cgns }));
    }

    #[test]
    fn numbers_parse() {
        let n = numbers("re 1e6 und 1,5 mm und 3.2 m/s und 10^5");
        let v: Vec<f64> = n.iter().map(|x| x.0).collect();
        assert_eq!(v, vec![1e6, 1.5, 3.2, 1e5]);
        assert_eq!(n[1].1, "mm");
        assert_eq!(n[2].1, "m/s");
    }

    #[test]
    fn image_roles_and_fem() {
        let a = actions("Das Profil ist ein Loch, der Hintergrund ist Luft. Bild ist 2 m breit", true);
        assert!(a.contains(&Action::ImageObjectRole { role: RegionRole::Ignore }), "{a:?}");
        assert!(a.contains(&Action::ImageBackgroundRole { role: RegionRole::Fluid }), "{a:?}");
        assert!(a.contains(&Action::ImageWidth { value: 2.0 }));
        let b = actions("FEM Spannungsanalyse mit Elementen zweiter Ordnung", false);
        assert!(b.contains(&Action::Application { value: Application::Fem }));
        assert!(b.contains(&Action::Order { value: 2 }));
    }

    #[test]
    fn apply_changes_project() {
        let mut p = Project::default();
        let ctx = Context { bbox_min: Some([0.0; 3]), bbox_max: Some([1.0, 0.2, 0.1]), planar: false };
        for s in suggest("Einlass links, Reynolds 1e6, feiner an der Hinterkante", &ctx) {
            s.action.apply(&mut p, &ctx);
        }
        assert_eq!(p.patches.rules.len(), 1);
        assert!((p.physics.flow.velocity - 1e6 * 1.5e-5 / 1.0).abs() < 1e-9);
        assert_eq!(p.mesh.refinements.len(), 1);
    }
}
