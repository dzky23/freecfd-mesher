//! Runs `freecfd-mesh run <project> --json` as a child process, so a crash
//! in a meshing kernel never takes the application down, and streams its
//! progress back to the UI.

use fcm_core::openfoam::FoamReport;
use fcm_core::volmesh::MeshStats;
use serde::Deserialize;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct JobResult {
    pub stats: MeshStats,
    pub exports: Vec<String>,
    pub openfoam: Vec<FoamReport>,
    pub warnings: Vec<String>,
    pub preview: Option<String>,
    pub seconds: f64,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Stage(String, f32),
    Log(String),
    Warning(String),
    Done(Box<JobResult>),
    Failed(String),
}

pub struct Worker {
    child: Child,
    rx: Receiver<Msg>,
    pub finished: bool,
}

/// The command-line mesher next to this executable (or on PATH).
pub fn cli_path() -> PathBuf {
    let name = if cfg!(windows) { "freecfd-mesh.exe" } else { "freecfd-mesh" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join(name);
            if p.exists() {
                return p;
            }
        }
    }
    PathBuf::from(name)
}

impl Worker {
    pub fn start(project: &Path, ctx: eframe::egui::Context) -> std::io::Result<Self> {
        let mut cmd = Command::new(cli_path());
        cmd.arg("run").arg(project).arg("--json").stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        let (tx, rx) = channel();
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let tx2 = tx.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let mut got_result = false;
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                    let _ = tx.send(Msg::Log(line));
                    continue;
                };
                let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                let msg = match v.get("type").and_then(|t| t.as_str()) {
                    Some("stage") => Msg::Stage(s("name"), v.get("fraction").and_then(|f| f.as_f64()).unwrap_or(0.0) as f32),
                    Some("log") => Msg::Log(s("message")),
                    Some("warning") => Msg::Warning(s("message")),
                    Some("result") => {
                        got_result = true;
                        match serde_json::from_value::<JobResult>(v["result"].clone()) {
                            Ok(r) => Msg::Done(Box::new(r)),
                            Err(e) => Msg::Failed(format!("could not read the result: {e}")),
                        }
                    }
                    Some("error") => {
                        got_result = true;
                        Msg::Failed(s("message"))
                    }
                    _ => Msg::Log(line),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            }
            if !got_result {
                let _ = tx.send(Msg::Failed(
                    "the mesher stopped unexpectedly (crash in the meshing kernel?). Try other settings, e.g. a coarser size or another 3D algorithm.".into(),
                ));
                ctx.request_repaint();
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if !line.trim().is_empty() && !line.trim_start().chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    let _ = tx2.send(Msg::Log(line));
                    ctx2.request_repaint();
                }
            }
        });
        Ok(Self { child, rx, finished: false })
    }

    pub fn poll(&mut self) -> Vec<Msg> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            if matches!(m, Msg::Done(_) | Msg::Failed(_)) {
                self.finished = true;
            }
            out.push(m);
        }
        out
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.finished = true;
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
        }
        let _ = self.child.try_wait();
    }
}

/// Is the command-line mesher reachable and does it find Gmsh?
pub fn probe() -> Result<String, String> {
    let mut cmd = Command::new(cli_path());
    cmd.arg("probe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output() {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.contains("not available") {
                Err(s)
            } else {
                Ok(s)
            }
        }
        Err(e) => Err(format!("{}: {e}", cli_path().display())),
    }
}
