//! `shhh` opens the window on your accounts. `--demo` opens it on the sample inbox instead,
//! `--mini` floats mini mode, and Rune's headless flags (`--snap`, `--scene`, …) render the
//! sample inbox without a window.

const HEADLESS: [&str; 12] = [
    "--snap", "--tree", "--trace", "--script", "--frames", "--strip", "--video", "--duration",
    "--until-idle", "--first-pixels", "--list-scenes", "--list-windows",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().any(|a| a == "--demo" || HEADLESS.contains(&a.as_str()));
    let full = args.iter().any(|a| a == "--full");
    let mini_flag = args.iter().any(|a| a == "--mini");
    if mini_flag && demo {
        shhh_app::mini::run();
        return;
    }
    if demo {
        shhh_app::menus::app().run();
        return;
    }
    shhh_app::logs::init(false);
    // One Shhh per data folder: a second launch brings the open one forward and leaves.
    let dir = shhh_app::backend::data_dir();
    if !shhh_app::single::claim(&dir) {
        tracing::info!("Shhh is already open; bringing it forward");
        shhh_app::single::hand_off(&dir);
        return;
    }
    shhh_app::updater::spawn_background(true);
    if full {
        shhh_app::menus::app()
            .init(|| shhh_app::State::live(shhh_app::live::Bridge::start()))
            .run();
    } else {
        shhh_app::mini::run_live();
    }
}
