fn main() {
    if std::env::args().any(|arg| arg == "--mini") {
        shhh_app::mini::run();
        return;
    }
    rune::run(shhh_app::app_spec());
}
