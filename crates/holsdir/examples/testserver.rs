//! Local file server for manual engine testing, e.g. the kill -9 resume check. Runs inside the
//! dev stack's api container, so the backend reaches it on its own loopback:
//!
//!   make testserver
//!   # then add http://127.0.0.1:9000/file/5368709120/big.bin?rate=50000000
//!   make testserver ARGS="verify /holsdir/downloads/<file> 5368709120"
//!
//! See tests/support/server.rs for the query options.

use std::io::Read;

#[path = "../tests/support/server.rs"]
mod server;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("verify") {
        verify(&args[1], args[2].parse().expect("size"));
        return;
    }
    let addr = args
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1:9000".into());
    let (addr, _) = server::spawn_on(addr.parse().expect("listen address")).await;
    println!("serving on http://{addr}/file/<size>/<name>");
    tokio::signal::ctrl_c().await.ok();
}

/// Checks that a downloaded file has exactly the server's byte pattern.
fn verify(path: &str, size: u64) {
    let mut f = std::fs::File::open(path).expect("open");
    let len = f.metadata().unwrap().len();
    assert_eq!(len, size, "size mismatch");
    let mut buf = vec![0u8; 8 << 20];
    let mut pos = 0u64;
    loop {
        let n = f.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        if let Some(i) = (0..n).find(|&i| buf[i] != server::byte_at(pos + i as u64)) {
            panic!("mismatch at byte {}", pos + i as u64);
        }
        pos += n as u64;
    }
    println!("OK: {size} bytes match");
}
