fn main() {
    // rust-embed needs the folder to exist at compile time, even before the web UI is built.
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    std::fs::create_dir_all(&dist).expect("create web/dist");
    println!("cargo:rerun-if-changed=../../web/dist");
    // sqlx::migrate!() embeds the migrations; rebuild when one is added or changed.
    println!("cargo:rerun-if-changed=migrations");
}
