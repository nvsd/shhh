//! The helper CEF starts for each of its child processes (renderer, GPU, network, …). It loads
//! the framework from the main app's bundle and hands over to CEF.

fn main() {
    #[cfg(target_os = "macos")]
    {
        use cef::*;
        let args = args::Args::new();
        let Ok(exe) = std::env::current_exe() else { std::process::exit(1) };
        let loader = library_loader::LibraryLoader::new(&exe, true);
        if !loader.load() {
            std::process::exit(1);
        }
        let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
        let code = execute_process(Some(args.as_main_args()), None::<&mut App>, std::ptr::null_mut());
        drop(loader);
        std::process::exit(code);
    }
}
