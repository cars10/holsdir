//! Runs the RAR volume reader over real downloads and prints what it makes of each part:
//! `cargo run -p holsdir --example rar_check -- <folder with RAR parts>`

use std::path::{Path, PathBuf};

use holsdir::engine::extract::volume;

fn main() {
    let dir = std::env::args().nth(1).expect("folder with RAR parts");
    let mut paths = walk(Path::new(&dir));
    paths.sort();
    for p in paths {
        let t = std::time::Instant::now();
        let v = volume::check(&p);
        let secs = t.elapsed().as_secs_f32();
        println!("{} -> {v:?} ({secs:.1}s)", p.display());
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}
