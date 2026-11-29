//! Manual check of the RAR volume reader against real downloads:
//! `HOLSDIR_RAR_DIR=<folder with RAR parts> cargo test -p holsdir --test rar_volumes -- --ignored --nocapture`

use holsdir::engine::extract::volume;

#[test]
#[ignore]
fn real_volumes() {
    let Ok(dir) = std::env::var("HOLSDIR_RAR_DIR") else {
        return;
    };
    let mut paths: Vec<_> = walk(std::path::Path::new(&dir));
    paths.sort();
    for p in paths {
        let t = std::time::Instant::now();
        let v = volume::check(&p);
        println!(
            "{} -> {v:?} ({:.1}s)",
            p.display(),
            t.elapsed().as_secs_f32()
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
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
