//! `shhh` floats over your desktop on your real accounts. `--demo` opens it on sample data
//! instead, `--notch` grows it out of the MacBook notch on sample data, and Rune's headless
//! flags (`--snap`, `--scene`, …) render headless without a window.

const HEADLESS: [&str; 12] = [
    "--snap", "--tree", "--trace", "--script", "--frames", "--strip", "--video", "--duration",
    "--until-idle", "--first-pixels", "--list-scenes", "--list-windows",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--notch") {
        shhh_app::notch::run();
        return;
    }
    if args.iter().any(|a| a == "--demo" || HEADLESS.contains(&a.as_str())) {
        shhh_app::mini::run();
        return;
    }
    shhh_app::logs::init(false);
    // One Shhh per data folder: a second launch hands off and leaves.
    let dir = shhh_app::backend::data_dir();
    if !shhh_app::single::claim(&dir) {
        tracing::info!("Shhh is already open; bringing it forward");
        shhh_app::single::hand_off(&dir);
        return;
    }
    shhh_app::updater::spawn_background(true);
    shhh_app::mini::run_live();
}
