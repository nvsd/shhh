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
        let mut app = rune::App::new(shhh_app::app_spec())
            .keep_running()
            .on_close_request(|s, tx| {
                if !s.prefs.run_in_background {
                    tx.quit();
                }
                rune::CloseResponse::Close
            });
        let handle = app.handle();
        app = app.init(move || shhh_app::State::live(shhh_app::live::Bridge::start(), handle));
        app.run();
    }
}
