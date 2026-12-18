//! `shhh` grows out of the MacBook notch on your real accounts. `--demo` opens it on sample
//! data instead, and Rune's headless flags (`--snap`, `--scene`, …) render it without a window.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--demo" || shhh_app::notch::HEADLESS.contains(&a.as_str())) {
        shhh_app::notch::run();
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
    shhh_app::notch::run_live();
}
