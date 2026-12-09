//! `freecfd-mesh intro`: a real (tiny) CFD simulation as the intro.
//!
//! A D2Q9 lattice-Boltzmann solver computes the flow around a cylinder; its
//! vorticity is drawn with ASCII shades while a Kármán vortex street forms,
//! then the FreeCFD logo builds up on top. Any key skips to the end.

use anyhow::Result;
use crossterm::{
    cursor, event, execute, queue,
    style::{Attribute, Color, Print, SetAttribute, SetForegroundColor},
    terminal,
};
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

pub const LOGO: [&str; 6] = [
    "███████╗██████╗ ███████╗███████╗ ██████╗███████╗██████╗ ",
    "██╔════╝██╔══██╗██╔════╝██╔════╝██╔════╝██╔════╝██╔══██╗",
    "█████╗  ██████╔╝█████╗  █████╗  ██║     █████╗  ██║  ██║",
    "██╔══╝  ██╔══██╗██╔══╝  ██╔══╝  ██║     ██╔══╝  ██║  ██║",
    "██║     ██║  ██║███████╗███████╗╚██████╗██║     ██████╔╝",
    "╚═╝     ╚═╝  ╚═╝╚══════╝╚══════╝ ╚═════╝╚═╝     ╚═════╝ ",
];
/// Columns of the logo that spell FREE (the rest is CFD).
const LOGO_SPLIT: usize = 32;
const TAGLINE: &str = "for open and curious minds";

const TEAL: (u8, u8, u8) = (70, 220, 200);
const ORANGE: (u8, u8, u8) = (255, 150, 60);

/// Static banner for `--help` and non-interactive terminals.
pub fn banner() -> String {
    let mut s = String::new();
    for l in LOGO {
        s.push_str("  ");
        s.push_str(l);
        s.push('\n');
    }
    s.push_str(&format!("  {:>56}\n", format!("Mesher {}  ·  {TAGLINE}", env!("CARGO_PKG_VERSION"))));
    s
}

// ---------------------------------------------------------------------------
// D2Q9 lattice Boltzmann

const W: [f32; 9] = [4.0 / 9.0, 1.0 / 9.0, 1.0 / 9.0, 1.0 / 9.0, 1.0 / 9.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0];
const CX: [i32; 9] = [0, 1, 0, -1, 0, 1, -1, -1, 1];
const CY: [i32; 9] = [0, 0, 1, 0, -1, 1, 1, -1, -1];
const OPP: [usize; 9] = [0, 3, 4, 1, 2, 7, 8, 5, 6];

struct Lbm {
    nx: usize,
    ny: usize,
    f: Vec<[f32; 9]>,
    tmp: Vec<[f32; 9]>,
    solid: Vec<bool>,
    ux: Vec<f32>,
    uy: Vec<f32>,
    /// passive dye released in streaks at the inlet (streaklines)
    dye: Vec<f32>,
    dye_tmp: Vec<f32>,
    omega: f32,
    u0: f32,
}

#[inline]
fn feq(rho: f32, ux: f32, uy: f32) -> [f32; 9] {
    let usq = 1.5 * (ux * ux + uy * uy);
    let mut out = [0.0; 9];
    for i in 0..9 {
        let cu = 3.0 * (CX[i] as f32 * ux + CY[i] as f32 * uy);
        out[i] = W[i] * rho * (1.0 + cu + 0.5 * cu * cu - usq);
    }
    out
}

impl Lbm {
    fn new(nx: usize, ny: usize, cyl: (f32, f32, f32), re: f32, u0: f32) -> Self {
        let n = nx * ny;
        let (cx, cy, r) = cyl;
        let mut solid = vec![false; n];
        let mut f = vec![[0.0; 9]; n];
        for y in 0..ny {
            for x in 0..nx {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                solid[y * nx + x] = dx * dx + dy * dy < r * r;
                // a one-sided push just behind the cylinder breaks the
                // symmetry, so the wake starts shedding within seconds
                let behind = dx > r && dx < 8.0 * r && dy.abs() < 2.0 * r;
                let kick = if behind { 0.25 * u0 } else { 0.0 };
                f[y * nx + x] = feq(1.0, u0, kick);
            }
        }
        let nu = u0 * 2.0 * r / re;
        let tau = 3.0 * nu + 0.5;
        Self { nx, ny, tmp: f.clone(), f, solid, ux: vec![u0; n], uy: vec![0.0; n], dye: vec![0.0; n], dye_tmp: vec![0.0; n], omega: 1.0 / tau, u0 }
    }

    fn step(&mut self) {
        let (nx, ny) = (self.nx, self.ny);
        // collision
        for k in 0..nx * ny {
            if self.solid[k] {
                continue;
            }
            let c = &mut self.f[k];
            let rho: f32 = c.iter().sum();
            let mut ux = 0.0;
            let mut uy = 0.0;
            for i in 0..9 {
                ux += CX[i] as f32 * c[i];
                uy += CY[i] as f32 * c[i];
            }
            ux /= rho;
            uy /= rho;
            self.ux[k] = ux;
            self.uy[k] = uy;
            let e = feq(rho, ux, uy);
            for i in 0..9 {
                c[i] += self.omega * (e[i] - c[i]);
            }
        }
        // streaming (periodic) with bounce-back on the cylinder
        for y in 0..ny {
            for x in 0..nx {
                let k = y * nx + x;
                for i in 0..9 {
                    let xs = (x as i32 - CX[i]).rem_euclid(nx as i32) as usize;
                    let ys = (y as i32 - CY[i]).rem_euclid(ny as i32) as usize;
                    let ks = ys * nx + xs;
                    self.tmp[k][i] = if self.solid[ks] { self.f[k][OPP[i]] } else { self.f[ks][i] };
                }
            }
        }
        std::mem::swap(&mut self.f, &mut self.tmp);
        // inlet: uniform flow; outlet: zero gradient
        let inflow = feq(1.0, self.u0, 0.0);
        for y in 0..ny {
            self.f[y * nx] = inflow;
            self.f[y * nx + nx - 1] = self.f[y * nx + nx - 2];
        }
        self.advect_dye();
    }

    /// Semi-Lagrangian advection of the dye with the current velocity.
    fn advect_dye(&mut self) {
        let (nx, ny) = (self.nx, self.ny);
        for y in 0..ny {
            for x in 0..nx {
                let k = y * nx + x;
                if x < 2 {
                    // streaks every 6 cells
                    self.dye_tmp[k] = if y % 6 < 2 { 1.0 } else { 0.0 };
                    continue;
                }
                let px = (x as f32 - self.ux[k]).clamp(0.0, (nx - 1) as f32);
                let py = (y as f32 - self.uy[k]).clamp(0.0, (ny - 1) as f32);
                let (x0, y0) = (px.floor() as usize, py.floor() as usize);
                let (x1, y1) = ((x0 + 1).min(nx - 1), (y0 + 1).min(ny - 1));
                let (fx, fy) = (px - x0 as f32, py - y0 as f32);
                let d = |xx: usize, yy: usize| self.dye[yy * nx + xx];
                self.dye_tmp[k] = (d(x0, y0) * (1.0 - fx) + d(x1, y0) * fx) * (1.0 - fy) + (d(x0, y1) * (1.0 - fx) + d(x1, y1) * fx) * fy;
                if self.solid[k] {
                    self.dye_tmp[k] = 0.0;
                }
            }
        }
        std::mem::swap(&mut self.dye, &mut self.dye_tmp);
    }

    fn vorticity(&self, x: usize, y: usize) -> f32 {
        let nx = self.nx;
        let (xm, xp) = (x.saturating_sub(1), (x + 1).min(nx - 1));
        let (ym, yp) = (y.saturating_sub(1), (y + 1).min(self.ny - 1));
        let dvdx = self.uy[y * nx + xp] - self.uy[y * nx + xm];
        let dudy = self.ux[yp * nx + x] - self.ux[ym * nx + x];
        dvdx - dudy
    }
}

// ---------------------------------------------------------------------------

const SHADES: &[u8] = b" .:-=+*#%@";

fn lerp(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let m = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * t) as u8;
    Color::Rgb { r: m(a.0, b.0), g: m(a.1, b.1), b: m(a.2, b.2) }
}

struct RawGuard;

impl Drop for RawGuard {
    fn drop(&mut self) {
        let mut out = std::io::stdout();
        let _ = execute!(out, SetAttribute(Attribute::Reset), cursor::Show);
        let _ = terminal::disable_raw_mode();
    }
}

/// Play the intro. Returns early (printing the banner) when stdout is not
/// an interactive terminal or too small.
pub fn run(looping: bool) -> Result<()> {
    let mut out = std::io::stdout();
    let (cols, rows) = terminal::size().unwrap_or((0, 0));
    if !out.is_terminal() || cols < 64 || rows < 18 {
        print!("{}", banner());
        return Ok(());
    }
    let cols = cols.min(200) as usize;
    let rows = rows.min(60) as usize;
    // two simulation cells per text row: characters are about twice as tall as wide
    let nx = cols;
    let ny = (rows - 1) * 2;
    let r = (ny as f32 * 0.055).max(3.0);
    let cyl = (nx as f32 * 0.16, ny as f32 * 0.66 + 0.4, r);
    let mut sim = Lbm::new(nx, ny, cyl, 150.0, 0.09);
    for _ in 0..300 {
        sim.step();
    }

    terminal::enable_raw_mode()?;
    let _guard = RawGuard;
    execute!(out, cursor::Hide, terminal::Clear(terminal::ClearType::All))?;

    let logo_w = LOGO[0].chars().count();
    let logo_x = cols.saturating_sub(logo_w) / 2;
    let logo_y = (rows as f32 * 0.12) as usize;
    let tag_y = logo_y + LOGO.len() + 1;
    let tagline = format!("Mesher {}  ·  {TAGLINE}", env!("CARGO_PKG_VERSION"));
    let tag_x = logo_x + logo_w.saturating_sub(tagline.chars().count());
    let hint = "freecfd-mesh --help";

    let fps = 30.0;
    let frame = Duration::from_secs_f32(1.0 / fps);
    let t_logo = 3.0f32;
    let t_tag = 5.0f32;
    let t_end = 9.5f32;
    let steps_per_frame = 28;
    let w_scale = 0.22 / (sim.u0 / r);
    let start = Instant::now();
    let mut skip = false;
    let mut buf = String::with_capacity(cols * rows * 24);
    loop {
        let t0 = Instant::now();
        let mut t = start.elapsed().as_secs_f32();
        if skip {
            t = t.max(t_end);
        }
        for _ in 0..steps_per_frame {
            sim.step();
        }
        // draw
        buf.clear();
        queue!(out, cursor::MoveTo(0, 0))?;
        let reveal = ((t - t_logo) / 1.4).clamp(0.0, 1.0) * (logo_w as f32 + 6.0);
        let mut last: Option<Color> = None;
        let logo_rows: Vec<Vec<char>> = LOGO.iter().map(|l| l.chars().collect()).collect();
        for row in 0..rows - 1 {
            for col in 0..cols {
                let (ch, color, bold) = {
                    // logo on top
                    let lr = row.wrapping_sub(logo_y);
                    let lc = col.wrapping_sub(logo_x);
                    let logo_ch = if lr < LOGO.len() && lc < logo_w { Some(logo_rows[lr][lc]) } else { None };
                    let tag_c = col.wrapping_sub(tag_x);
                    let typed = (((t - t_tag) / 1.6).clamp(0.0, 1.0) * tagline.chars().count() as f32) as usize;
                    if let Some(c) = logo_ch.filter(|c| *c != ' ' && (lc as f32) < reveal) {
                        let edge = reveal - lc as f32;
                        let base = if lc < LOGO_SPLIT { TEAL } else { ORANGE };
                        let col = if edge < 3.0 && reveal < logo_w as f32 + 5.0 { lerp((255, 255, 255), base, edge / 3.0) } else { lerp(base, base, 0.0) };
                        (c, col, true)
                    } else if row == tag_y && tag_c < typed {
                        let c = tagline.chars().nth(tag_c).unwrap_or(' ');
                        (c, Color::Rgb { r: 200, g: 205, b: 215 }, false)
                    } else if row == rows - 2 && t > t_end - 1.5 && col >= cols - hint.len() - 2 && col < cols - 2 {
                        let c = hint.as_bytes()[col - (cols - hint.len() - 2)] as char;
                        (c, Color::Rgb { r: 110, g: 115, b: 125 }, false)
                    } else {
                        let (y0, y1) = (row * 2, row * 2 + 1);
                        let s0 = sim.solid[y0 * nx + col];
                        let s1 = sim.solid[y1 * nx + col];
                        if s0 || s1 {
                            ('█', Color::Rgb { r: 225, g: 228, b: 236 }, true)
                        } else {
                            let w = 0.5 * (sim.vorticity(col, y0) + sim.vorticity(col, y1)) * w_scale;
                            // a small dead zone keeps the free stream clean
                            let a = ((w.abs() - 0.05) / 0.95).max(0.0);
                            // log scale: vortex cores show a gradient instead of a solid blob
                            let a = ((1.0 + 6.0 * a).ln() / 7.0f32.ln()).min(1.0);
                            let lvl = (a * (SHADES.len() - 1) as f32).ceil() as usize;
                            let dye = 0.5 * (sim.dye[y0 * nx + col] + sim.dye[y1 * nx + col]);
                            if lvl == 0 && dye > 0.18 {
                                // streaklines between the vortices
                                let c = if dye > 0.6 { '~' } else if dye > 0.35 { '-' } else { '.' };
                                (c, lerp((40, 48, 62), (120, 132, 150), dye), false)
                            } else {
                                let c = SHADES[lvl.min(SHADES.len() - 1)] as char;
                                let color = if w > 0.0 { lerp((90, 40, 20), ORANGE, a.powf(0.5)) } else { lerp((20, 50, 90), (90, 200, 255), a.powf(0.5)) };
                                (c, color, false)
                            }
                        }
                    }
                };
                if last != Some(color) {
                    queue!(out, Print(std::mem::take(&mut buf)), SetForegroundColor(color))?;
                    last = Some(color);
                }
                let _ = bold;
                buf.push(ch);
            }
            buf.push_str("\r\n");
        }
        queue!(out, Print(std::mem::take(&mut buf)))?;
        out.flush()?;

        // input: any key skips, Ctrl+C or q quits
        while event::poll(Duration::ZERO)? {
            if let event::Event::Key(k) = event::read()? {
                if k.kind != event::KeyEventKind::Press {
                    continue;
                }
                let quit = matches!(k.code, event::KeyCode::Char('q') | event::KeyCode::Esc)
                    || (k.code == event::KeyCode::Char('c') && k.modifiers.contains(event::KeyModifiers::CONTROL));
                if quit || skip {
                    return finish(&mut out, rows);
                }
                skip = true;
            }
        }
        if t >= t_end && !looping {
            break;
        }
        if let Some(rest) = frame.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    finish(&mut out, rows)
}

fn finish(out: &mut std::io::Stdout, rows: usize) -> Result<()> {
    execute!(out, SetAttribute(Attribute::Reset), cursor::MoveTo(0, rows as u16 - 1), cursor::Show)?;
    terminal::disable_raw_mode()?;
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_is_rectangular() {
        let w = LOGO[0].chars().count();
        assert!(LOGO.iter().all(|l| l.chars().count() == w));
    }

    #[test]
    fn wake_sheds_vortices() {
        // after a while the wake behind the cylinder is no longer symmetric
        let (nx, ny) = (100, 40);
        let mut s = Lbm::new(nx, ny, (16.0, 20.4, 3.0), 160.0, 0.09);
        for _ in 0..2500 {
            s.step();
        }
        let x = 45;
        let mut asym = 0.0f32;
        for y in 0..ny / 2 {
            asym += (s.uy[y * nx + x] + s.uy[(ny - 1 - y) * nx + x]).abs();
        }
        assert!(asym > 1e-3, "no shedding: {asym}");
        assert!(s.ux.iter().all(|v| v.is_finite() && v.abs() < 0.5), "unstable");
    }
}
