//! `freecfd-mesh`: command-line front end of FreeCFD Mesher.
//!
//! The GUI uses `freecfd-mesh run <project> --json` as its meshing worker, so
//! every mesh the GUI makes can be reproduced from the command line.

mod intro;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use fcm_core::intent::{self, IntentBackend};
use fcm_core::project::*;
use fcm_engine::{Event, MeshBackend};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "freecfd-mesh",
    version,
    about = "FreeCFD Mesher: 2D, shell and volume meshes for CFD, FEM and multiphysics.\nAlpha for testers: work in progress, some modules are not tested yet.",
    before_help = intro::banner()
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Domain {
    External,
    Internal,
}

#[derive(Clone, Copy, ValueEnum)]
enum App {
    Cfd,
    Fem,
    Multiphysics,
}

#[derive(Subcommand)]
enum Cmd {
    /// Mesh a project file.
    Run {
        project: PathBuf,
        /// Print progress as JSON lines (used by the GUI).
        #[arg(long)]
        json: bool,
    },
    /// Create a project file for an input (STL/OBJ/PLY/3MF, STEP/IGES, image).
    Init {
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "cfd")]
        app: App,
        #[arg(long, value_enum)]
        domain: Option<Domain>,
        /// Export formats, e.g. -f msh -f openfoam
        #[arg(short, long = "format")]
        formats: Vec<String>,
        /// Describe the setup in words; suggestions are applied.
        #[arg(long)]
        describe: Option<String>,
    },
    /// Init + run in one go, without keeping a project file.
    Mesh {
        input: PathBuf,
        #[arg(long, value_enum, default_value = "cfd")]
        app: App,
        #[arg(long, value_enum)]
        domain: Option<Domain>,
        #[arg(short, long = "format")]
        formats: Vec<String>,
        #[arg(long)]
        describe: Option<String>,
        /// Output folder
        #[arg(short, long, default_value = "mesh")]
        out: PathBuf,
        /// Target surface element size in m
        #[arg(long)]
        size: Option<f64>,
        /// Shell mesh only (no volume)
        #[arg(long)]
        surface: bool,
        /// Prism boundary layers
        #[arg(long)]
        layers: Option<u32>,
        /// Element order (2 = quadratic)
        #[arg(long)]
        order: Option<u32>,
    },
    /// Check a surface file and report problems.
    Check {
        input: PathBuf,
        /// Also repair and write <name>_repaired.stl
        #[arg(long)]
        repair: bool,
    },
    /// Show the settings a description would set.
    Suggest {
        text: String,
        /// Apply to this project file
        #[arg(long)]
        apply: Option<PathBuf>,
    },
    /// Show which meshing backends are available.
    Probe,
    /// Play the intro.
    Intro {
        /// Keep the flow running until a key is pressed.
        #[arg(long = "loop")]
        looping: bool,
    },
}

fn parse_format(s: &str) -> Result<ExportFormat> {
    let s = s.to_ascii_lowercase();
    for f in ExportFormat::ALL {
        if f.extension() == s || format!("{f:?}").to_ascii_lowercase() == s {
            return Ok(f);
        }
    }
    match s.as_str() {
        "foam" | "polymesh" => Ok(ExportFormat::OpenFoam),
        "abaqus" | "calculix" => Ok(ExportFormat::Inp),
        "nastran" => Ok(ExportFormat::Bdf),
        "gmsh" => Ok(ExportFormat::Msh),
        _ => bail!("unknown format '{s}'; use one of: {}", ExportFormat::ALL.map(|f| f.extension()).join(", ")),
    }
}

fn make_project(input: &Path, app: App, domain: Option<Domain>, formats: &[String], describe: Option<&str>) -> Result<Project> {
    let mut p = Project::default().with_input(&input.to_string_lossy());
    p.physics.application = match app {
        App::Cfd => Application::Cfd,
        App::Fem => Application::Fem,
        App::Multiphysics => Application::Multiphysics,
    };
    if p.physics.application == Application::Fem {
        p.physics.domain = FlowDomain::Internal;
        p.export.formats = vec![ExportFormat::Msh, ExportFormat::Inp, ExportFormat::Vtu];
    }
    if p.physics.application == Application::Multiphysics {
        p.physics.solid_region = true;
    }
    if let Some(d) = domain {
        p.physics.domain = match d {
            Domain::External => FlowDomain::External,
            Domain::Internal => FlowDomain::Internal,
        };
    }
    if !formats.is_empty() {
        p.export.formats = formats.iter().map(|f| parse_format(f)).collect::<Result<_>>()?;
    }
    if let Some(text) = describe {
        let mut ctx = intent::Context { planar: p.input.kind == InputKind::Image, ..Default::default() };
        if p.input.kind == InputKind::Surface {
            if let Ok(m) = fcm_core::io::read_surface(input) {
                let (a, b) = m.bbox();
                ctx.bbox_min = Some(a.to_array());
                ctx.bbox_max = Some(b.to_array());
            }
        }
        for s in intent::RuleBased.suggest(text, &ctx) {
            eprintln!("  + {}", s.en);
            s.action.apply(&mut p, &ctx);
        }
    }
    Ok(p)
}

fn run(p: &Project, file: Option<&Path>, json: bool) -> Result<()> {
    let backend = fcm_engine::GmshBackend;
    let stdout = std::sync::Mutex::new(std::io::stdout());
    let report = |e: Event| {
        let mut o = stdout.lock().unwrap();
        if json {
            let _ = writeln!(o, "{}", serde_json::to_string(&e).unwrap());
        } else {
            match e {
                Event::Stage { name, fraction } => {
                    let _ = writeln!(o, "[{:>3.0}%] {name}", fraction * 100.0);
                }
                Event::Log { message } => {
                    let _ = writeln!(o, "      {message}");
                }
                Event::Warning { message } => {
                    let _ = writeln!(o, "  (!) {message}");
                }
            }
        }
        let _ = o.flush();
    };
    match backend.run(p, file, &report) {
        Ok(r) => {
            if json {
                println!("{}", serde_json::json!({"type": "result", "result": r}));
            } else {
                println!("\nDone in {:.1} s: {} cells, {} points", r.seconds, r.stats.cells, r.stats.points);
                for (t, n) in &r.stats.cell_types {
                    println!("  {n:>10} {t}");
                }
                println!("  quality (scaled Jacobian): min {:.3}, mean {:.3}", r.stats.quality_min, r.stats.quality_mean);
                for (name, kind, n) in &r.stats.patches {
                    println!("  patch {name:<20} {kind:<10} {n} faces");
                }
                for f in &r.openfoam {
                    println!(
                        "  OpenFOAM {}: {} cells, max non-orthogonality {:.1} deg (avg {:.1}), {} negative volumes",
                        if f.region.is_empty() { "mesh" } else { &f.region },
                        f.cells,
                        f.max_non_orthogonality_deg,
                        f.avg_non_orthogonality_deg,
                        f.negative_volumes
                    );
                }
                for e in &r.exports {
                    println!("  wrote {e}");
                }
            }
            Ok(())
        }
        Err(e) => {
            if json {
                println!("{}", serde_json::json!({"type": "error", "message": format!("{e:#}")}));
                std::process::exit(2);
            }
            Err(e)
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Run { project, json } => {
            let p = Project::load(&project)?;
            run(&p, Some(&project), json)
        }
        Cmd::Init { input, output, app, domain, formats, describe } => {
            let p = make_project(&input, app, domain, &formats, describe.as_deref())?;
            let out = output.unwrap_or_else(|| input.with_extension(PROJECT_EXTENSION));
            let mut p2 = p.clone();
            // store the input relative to the project file when possible
            if let (Some(dir), Ok(abs)) = (out.parent(), std::fs::canonicalize(&input)) {
                if let Ok(d) = std::fs::canonicalize(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }) {
                    if let Ok(rel) = abs.strip_prefix(&d) {
                        p2.input.path = rel.to_string_lossy().to_string();
                    }
                }
            }
            p2.save(&out)?;
            println!("wrote {}", out.display());
            Ok(())
        }
        Cmd::Mesh { input, app, domain, formats, describe, out, size, surface, layers, order } => {
            let mut p = make_project(&input, app, domain, &formats, describe.as_deref())?;
            p.input.path = input.to_string_lossy().to_string();
            p.export.output_dir = out.to_string_lossy().to_string();
            if let Some(s) = size {
                p.mesh.size_surface = s;
            }
            if surface {
                p.mesh.dimension = MeshDimension::Surface;
            }
            if let Some(n) = layers {
                p.mesh.boundary_layer.enabled = n > 0;
                p.mesh.boundary_layer.layers = n.max(1);
            }
            if let Some(o) = order {
                p.mesh.order = o;
            }
            run(&p, None, false)
        }
        Cmd::Check { input, repair } => {
            let mut m = fcm_core::io::read_surface(&input)?;
            let r = m.check();
            println!("{}", serde_json::to_string_pretty(&r)?);
            println!("watertight: {}", r.watertight());
            if repair {
                let log = m.repair(&Default::default());
                println!("repair: {}", serde_json::to_string(&log)?);
                let r2 = m.check();
                println!("after repair: watertight {}, volume {:.6e}", r2.watertight(), r2.volume);
                let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("surface");
                let out = input.with_file_name(format!("{stem}_repaired.stl"));
                fcm_core::io::write_stl_binary(&m, &out)?;
                println!("wrote {}", out.display());
            }
            Ok(())
        }
        Cmd::Suggest { text, apply } => {
            let ctx = intent::Context::default();
            let sugg = intent::RuleBased.suggest(&text, &ctx);
            for s in &sugg {
                println!("- {}   [{}]", s.en, serde_json::to_string(&s.action)?);
            }
            if let Some(path) = apply {
                let mut p = Project::load(&path).with_context(|| format!("loading {}", path.display()))?;
                for s in &sugg {
                    s.action.apply(&mut p, &ctx);
                }
                p.save(&path)?;
                println!("updated {}", path.display());
            }
            Ok(())
        }
        Cmd::Intro { looping } => intro::run(looping),
        Cmd::Probe => {
            for b in fcm_engine::backends() {
                match b.probe() {
                    Ok(v) => println!("{}: {v}", b.name()),
                    Err(e) => println!("{}: not available ({e})", b.name()),
                }
            }
            Ok(())
        }
    }
}
