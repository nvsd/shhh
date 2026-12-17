//! `shhh-auth --socket <path>`: Shhh's sign-in keeper. The app starts it; it keeps running.

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut socket: Option<PathBuf> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--version" => {
                println!("shhh-auth {} (protocol {})", env!("CARGO_PKG_VERSION"), shhh_auth::PROTOCOL_VERSION);
                return;
            }
            _ => {}
        }
    }
    let Some(socket) = socket else {
        eprintln!("usage: shhh-auth --socket <path>");
        std::process::exit(2);
    };
    #[cfg(unix)]
    if let Err(e) = shhh_auth::server::serve(&socket) {
        eprintln!("shhh-auth: {e}");
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        eprintln!("shhh-auth runs on macOS and Linux");
        std::process::exit(1);
    }
}
