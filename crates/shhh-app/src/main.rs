//! `shhh` opens the window on your accounts. `--demo` opens it on the sample inbox instead,
//! `--mini` floats mini mode, and Rune's headless flags (`--snap`, `--scene`, …) render the
//! sample inbox without a window.

const HEADLESS: [&str; 12] = [
    "--snap", "--tree", "--trace", "--script", "--frames", "--strip", "--video", "--duration",
    "--until-idle", "--first-pixels", "--list-scenes", "--list-windows",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mini") {
        shhh_app::mini::run();
        return;
    }
    let demo = args.iter().any(|a| a == "--demo" || HEADLESS.contains(&a.as_str()));
    if demo {
        rune::run(shhh_app::app_spec());
    } else {
        shhh_app::logs::init(false);
        rune::App::new(shhh_app::app_spec())
            .init(|| shhh_app::State::live(shhh_app::live::Bridge::start()))
            .run();
    }
}
