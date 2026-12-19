//! CEF's side of the browser: starting it, the one page, and the handlers that hear from it.
//! Everything here runs on CEF's UI thread (the main thread on macOS), so the engine lives in a
//! thread-local and commands from Shhh arrive as posted tasks.

use std::cell::RefCell;
use std::io::BufRead;
use std::time::Instant;

use cef::*;

use crate::layout::Size;
use crate::machine::{self, Effect, Event, State};
use crate::wire::{self, Cmd, Out};
use crate::mac::Shell;

/// Where the browser goes when it's opened without an address.
const HOME: &str = "https://www.google.com/";

// CEF's `cef_event_flags_t`.
const SHIFT: u32 = 1 << 1;
const COMMAND: u32 = 1 << 7;

/// The page's browser, which CEF makes asynchronously.
enum Page {
    /// Not asked for yet; `go` is where to go once it exists.
    Unborn { go: Option<String> },
    /// Asked for; CEF hasn't handed it over yet.
    Creating { go: Option<String> },
    Ready(Browser),
    Closed,
}

struct Engine {
    state: State,
    start: Instant,
    page: Page,
    /// The window, made the first time the browser is shown.
    shell: Option<Shell>,
    client: Client,
    /// Keeps DevTools messages coming to [`Tap`] while the page lives.
    devtools: Option<Registration>,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

fn now() -> f64 {
    ENGINE.with_borrow(|e| e.as_ref().map_or(0.0, |e| e.start.elapsed().as_secs_f64()))
}

/// Feed one event through the window's machine and run what it asks for.
fn on(event: Event) {
    let fx = ENGINE.with_borrow_mut(|e| e.as_mut().map(|e| machine::step(&mut e.state, event)));
    for effect in fx.unwrap_or_default() {
        run(effect);
    }
}

fn run(effect: Effect) {
    match effect {
        Effect::Load(url) => load(address(&url)),
        Effect::Place { size, drop } => place(size, drop),
        Effect::Retract => with_shell(Shell::retract),
        Effect::Hide => with_shell(Shell::hide),
        Effect::Focus => {
            with_shell(Shell::focus);
            if let Some(host) = browser().and_then(|b| b.host()) {
                host.set_focus(1);
            }
        }
        Effect::Say(out) => wire::say(&out),
        Effect::WakeAfter(seconds) => {
            let mut task = Tick::new();
            post_delayed_task(ThreadId::UI, Some(&mut task), (seconds * 1000.0).ceil() as i64 + 5);
        }
        Effect::Quit => quit(),
    }
}

fn with_shell(f: fn(&Shell)) {
    ENGINE.with_borrow(|e| {
        if let Some(shell) = e.as_ref().and_then(|e| e.shell.as_ref()) {
            f(shell);
        }
    });
}

fn browser() -> Option<Browser> {
    ENGINE.with_borrow(|e| match e.as_ref().map(|e| &e.page) {
        Some(Page::Ready(b)) => Some(b.clone()),
        _ => None,
    })
}

/// Go somewhere: now if the page exists, or as soon as it does.
fn load(url: String) {
    let ready = ENGINE.with_borrow_mut(|e| {
        let e = e.as_mut()?;
        match &mut e.page {
            Page::Unborn { go } | Page::Creating { go } => {
                *go = Some(url.clone());
                None
            }
            Page::Ready(b) => Some(b.clone()),
            Page::Closed => None,
        }
    });
    if let Some(frame) = ready.and_then(|b| b.main_frame()) {
        frame.load_url(Some(&CefString::from(url.as_str())));
    }
}

/// Put the window in place, making it (and the page in it) the first time.
fn place(size: Size, drop: bool) {
    let made = ENGINE.with_borrow_mut(|e| {
        let e = e.as_mut()?;
        let shell = e.shell.get_or_insert_with(Shell::new);
        shell.place(size, drop);
        let Page::Unborn { go } = &mut e.page else { return None };
        let go = go.take().unwrap_or_else(|| HOME.to_owned());
        e.page = Page::Creating { go: None };
        Some((shell.page_view(), shell.page_bounds(), go, e.client.clone()))
    });
    let Some((parent, bounds, go, mut client)) = made else { return };
    let info = WindowInfo { runtime_style: RuntimeStyle::ALLOY, ..Default::default() }.set_as_child(parent, &bounds);
    let settings = BrowserSettings { background_color: 0xFF00_0000, ..Default::default() };
    browser_host_create_browser(Some(&info), Some(&mut client), Some(&CefString::from(go.as_str())), Some(&settings), None, None);
}

/// How long the browser may take to close before the process ends without it, in ms.
const CLOSE_GRACE_MS: i64 = 1500;

fn quit() {
    match browser() {
        // The process ends in `on_before_close`, or after a grace period if CEF never gets there.
        Some(b) => {
            if let Some(host) = b.host() {
                host.close_browser(1);
            }
            let mut task = Exit::new();
            post_delayed_task(ThreadId::UI, Some(&mut task), CLOSE_GRACE_MS);
        }
        None => quit_message_loop(),
    }
}

/// What was typed, as an address: kept when it has a scheme, given `https://` when it looks
/// like a host, and searched for otherwise.
fn address(typed: &str) -> String {
    let typed = typed.trim();
    if typed.contains("://") || ["about:", "data:", "file:", "chrome:"].iter().any(|s| typed.starts_with(s)) {
        return typed.to_owned();
    }
    let host_like = !typed.contains(char::is_whitespace)
        && (typed.contains('.') || typed.starts_with("localhost"))
        && !typed.starts_with('.')
        && !typed.ends_with('.');
    if host_like {
        return format!("https://{typed}");
    }
    let mut q = String::with_capacity(typed.len() + 32);
    q.push_str("https://www.google.com/search?q=");
    for b in typed.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => q.push(b as char),
            b' ' => q.push('+'),
            _ => {
                q.push('%');
                q.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0').to_ascii_uppercase());
                q.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0').to_ascii_uppercase());
            }
        }
    }
    q
}

/// Commands from Shhh, read on their own thread and handed to the UI thread.
fn read_commands() {
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(cmd) = wire::parse(&line) {
                let mut task = Command::new(RefCell::new(Some(cmd)));
                post_task(ThreadId::UI, Some(&mut task));
            }
        }
        // Shhh is gone.
        let mut task = Command::new(RefCell::new(Some(Cmd::Quit)));
        post_task(ThreadId::UI, Some(&mut task));
    });
}

fn command(cmd: Cmd) {
    let now = now();
    match cmd {
        Cmd::Open { size, url } => on(Event::Open { size, url, now }),
        Cmd::Size(size) => on(Event::Size(size)),
        Cmd::Close => on(Event::Close { now }),
        Cmd::Quit => on(Event::Quit),
        Cmd::Back => {
            if let Some(b) = browser() {
                b.go_back();
            }
        }
        Cmd::Forward => {
            if let Some(b) = browser() {
                b.go_forward();
            }
        }
        Cmd::Reload => {
            if let Some(b) = browser() {
                b.reload();
            }
        }
        Cmd::Cdp(message) => devtools(&message),
    }
}

/// Hands a DevTools message to the page; answers it with an error when there's no page yet.
fn devtools(message: &str) {
    let sent = browser().and_then(|b| b.host()).is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        let id = request_id(message).unwrap_or(0);
        wire::say(&Out::Cdp(format!(r#"{{"id":{id},"error":{{"code":-32000,"message":"No page open in Shhh Browser yet"}}}}"#)));
    }
}

/// The `"id"` of a DevTools request, read without a JSON parser.
fn request_id(message: &str) -> Option<u64> {
    let at = message.find("\"id\"")? + 4;
    let rest = message[at..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

// Every DevTools result and event, passed to Shhh as Chromium wrote it.
wrap_dev_tools_message_observer! {
    struct Tap;

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> ::std::os::raw::c_int {
            if let Some(json) = message.and_then(|m| std::str::from_utf8(m).ok()) {
                wire::say(&Out::Cdp(json.to_owned()));
            }
            1
        }
    }
}

wrap_task! {
    struct Command {
        cmd: RefCell<Option<Cmd>>,
    }

    impl Task {
        fn execute(&self) {
            if let Some(cmd) = self.cmd.borrow_mut().take() {
                command(cmd);
            }
        }
    }
}

wrap_task! {
    struct Exit;

    impl Task {
        fn execute(&self) {
            quit_message_loop();
        }
    }
}

wrap_task! {
    struct Tick;

    impl Task {
        fn execute(&self) {
            on(Event::Tick { now: now() });
        }
    }
}

wrap_app! {
    pub struct BrowserApp;

    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(Process::new())
        }
    }
}

wrap_browser_process_handler! {
    struct Process;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            let start = Instant::now();
            let client = PageClient::new();
            let state = State::Hidden { since: 0.0, size: Size::Half };
            ENGINE.with_borrow_mut(|e| *e = Some(Engine { state, start, page: Page::Unborn { go: None }, shell: None, client, devtools: None }));
            read_commands();
            // Never opened: quit after a while like any put-away browser.
            run(Effect::WakeAfter(machine::IDLE_QUIT));
        }
    }
}

wrap_client! {
    struct PageClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Display::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(Keys::new())
        }
    }
}

wrap_life_span_handler! {
    struct Life;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser.cloned() else { return };
            let go = ENGINE.with_borrow_mut(|e| {
                let e = e.as_mut()?;
                let go = match std::mem::replace(&mut e.page, Page::Ready(browser.clone())) {
                    Page::Creating { go } | Page::Unborn { go } => go,
                    Page::Ready(_) | Page::Closed => None,
                };
                if let Some(shell) = &e.shell {
                    shell.adopt(browser.host().map_or(std::ptr::null_mut(), |h| h.window_handle()));
                }
                go
            });
            if let Some(url) = go {
                load(url);
            }
            if let Some(host) = browser.host() {
                host.set_focus(1);
                let registration = host.add_dev_tools_message_observer(Some(&mut Tap::new()));
                ENGINE.with_borrow_mut(|e| {
                    if let Some(e) = e.as_mut() {
                        e.devtools = registration;
                    }
                });
            }
        }

        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // One page, no windows: a link that wants a new one opens here instead.
            if let (Some(frame), Some(url)) = (browser.and_then(|b| b.main_frame()), target_url) {
                frame.load_url(Some(url));
            }
            1
        }

        /// The window is ours and borderless, so CEF's usual close (asking the window to close)
        /// would go nowhere: take CEF's view out of the window instead, and CEF finishes.
        fn do_close(&self, _browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            ENGINE.with_borrow(|e| {
                if let Some(shell) = e.as_ref().and_then(|e| e.shell.as_ref()) {
                    shell.release();
                }
            });
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e.as_mut() {
                    e.page = Page::Closed;
                    e.devtools = None;
                }
            });
            quit_message_loop();
        }
    }
}

wrap_display_handler! {
    struct Display;

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(title) = title {
                wire::say(&Out::Title(title.to_string()));
            }
        }
    }
}

wrap_keyboard_handler! {
    struct Keys;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: *mut u8,
            _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let (Some(browser), Some(event)) = (browser, event) else { return 0 };
            if event.type_ != KeyEventType::RAWKEYDOWN || event.modifiers & COMMAND == 0 {
                return 0;
            }
            i32::from(shortcut(browser, event.windows_key_code, event.modifiers & SHIFT != 0))
        }
    }
}

/// ⌘ shortcuts. There's no menu bar to give the usual ones, so the editing keys are here too.
fn shortcut(browser: &Browser, key: i32, shift: bool) -> bool {
    let frame = || browser.focused_frame().or_else(|| browser.main_frame());
    let now = now();
    match u8::try_from(key).unwrap_or(0) {
        b'W' => on(Event::Close { now }),
        b'L' => wire::say(&Out::Address),
        b'1' => on(Event::Size(Size::Half)),
        b'2' => on(Event::Size(Size::Most)),
        b'3' => on(Event::Size(Size::Full)),
        b'R' => browser.reload(),
        // VK_OEM_4 and VK_OEM_6: [ and ].
        0xDB => browser.go_back(),
        0xDD => browser.go_forward(),
        b'C' => frame().iter().for_each(|f| f.copy()),
        b'V' => frame().iter().for_each(|f| f.paste()),
        b'X' => frame().iter().for_each(|f| f.cut()),
        b'A' => frame().iter().for_each(|f| f.select_all()),
        b'Z' if shift => frame().iter().for_each(|f| f.redo()),
        b'Z' => frame().iter().for_each(|f| f.undo()),
        _ => return false,
    }
    true
}

/// The browser's own app bundle. Left to itself CEF takes the outermost one, which is Shhh.app
/// when the browser ships inside it, and crashes looking for the browser's helpers there. Empty
/// (CEF's own guess) when it isn't running from a bundle.
fn bundle() -> String {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).unwrap_or_default();
    // shhh-browser.app/Contents/MacOS/shhh-browser
    let app = exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|e| e == "app"));
    app.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Starts CEF in this, the browser process, and runs it until the browser quits.
pub fn run_browser(args: &args::Args) {
    let cache = std::env::var("SHHH_BROWSER_DATA").unwrap_or_default();
    let settings = Settings {
        no_sandbox: 1,
        // Sign-ins and cookies outlive the browser, in Shhh's data folder.
        root_cache_path: CefString::from(cache.as_str()),
        cache_path: CefString::from(cache.as_str()),
        main_bundle_path: CefString::from(bundle().as_str()),
        persist_session_cookies: 1,
        background_color: 0xFF00_0000,
        ..Default::default()
    };
    let mut app = BrowserApp::new();
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        eprintln!("shhh-browser: CEF didn't start");
        std::process::exit(1);
    }
    run_message_loop();
    ENGINE.with_borrow_mut(|e| *e = None);
    shutdown();
}

/// Quit now (the app was told to terminate).
pub fn quit_now() {
    on(Event::Quit);
}
