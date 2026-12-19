//! Makes `shhh-browser.app` (shown as "Shhh Browser"): the browser, its five CEF helpers and the
//! Chromium Embedded Framework. `scripts/build-browser.sh` runs it after building.
//!
//! Usage: `shhh-browser-bundle <folder with the built binaries> <where to put the app>`

fn main() {
    #[cfg(target_os = "macos")]
    {
        use cef::build_util::mac::{BundleInfo, bundle};
        let mut args = std::env::args().skip(1);
        let (Some(built), Some(out)) = (args.next(), args.next()) else {
            eprintln!("usage: shhh-browser-bundle <folder with the built binaries> <where to put the app>");
            std::process::exit(2);
        };
        let info = BundleInfo::new("shhh-browser", "app.shhh.browser", "Shhh Browser", "English", semver::Version::new(0, 1, 0));
        match bundle(std::path::Path::new(&out), std::path::Path::new(&built), "shhh-browser", "shhh-browser-helper", None, info) {
            Ok(app) => println!("Bundled: {}", app.display()),
            Err(e) => {
                eprintln!("couldn't bundle the browser: {e}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("Shhh Browser bundles on macOS only, for now.");
        std::process::exit(1);
    }
}
