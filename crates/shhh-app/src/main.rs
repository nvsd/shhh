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
    if args.iter().any(|a| a == "--mini") {
        if !demo {
            shhh_app::updater::spawn_background(true);
        }
        shhh_app::mini::run();
        return;
    }
    if demo {
        rune::run(shhh_app::app_spec());
    } else {
        shhh_app::logs::init(false);
        shhh_app::updater::spawn_background(true);
        rune::App::new(shhh_app::app_spec())
            .init(|| shhh_app::State::live(shhh_app::live::Bridge::start()))
            .run();
    }
}
