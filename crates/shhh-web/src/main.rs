//! `shhh-web`: Shhh's sign-in window. A small web view that a sign-in opens when the network
//! only lets people in through its own web page (Google Messages today).
//!
//! Talks JSON lines. Each line on stdin is a job:
//!
//! ```json
//! {"url": "...", "title": "Sign in to Google",
//!  "cookies": [{"name": "SID", "domain": ".google.com", "required": true}],
//!  "extract_js": null}
//! ```
//!
//! With `cookies`, the window shows `url`, and once every required cookie is set it answers
//! `{"cookies": {"SID": "..."}}` (optional ones too, when present). With `extract_js`, it loads
//! `url` without showing the window (or showing it, with `"visible": true`, for a sign-in the
//! person finishes while the script waits), runs the script in the page (it may return a
//! promise), and answers `{"values": <the object the script produced>}`. An empty `url` runs the
//! script on the page already loaded, without loading it again. Closing the window answers
//! `{"error": "closed"}`. Cookies stay in this process between jobs, so a second job sees the
//! first job's sign-in. The process ends when stdin closes.
//!
//! A job may carry `"set_cookies": [{"name", "value", "domain"}]`, set before the page loads
//! (a session Shhh picked up from the person's own browser).
//!
//! Cookie values are written to stdout for Shhh and nowhere else: never logged.

#[cfg(any(target_os = "macos", windows))]
fn main() {
    real::run();
}

#[cfg(not(any(target_os = "macos", windows)))]
fn main() {
    // No web view on Linux builds (wry would need WebKitGTK). Answer every job with an error.
    use std::io::BufRead;
    for line in std::io::stdin().lock().lines() {
        if line.is_err() {
            break;
        }
        println!("{}", serde_json::json!({"error": "The sign-in window isn't available on this system."}));
    }
}

#[cfg(any(target_os = "macos", windows))]
mod real {
    use std::io::{BufRead, Write};
    use std::time::{Duration, Instant};

    use serde_json::{Map, Value, json};
    use tao::dpi::LogicalSize;
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget};
    #[cfg(target_os = "macos")]
    use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS, WindowExtMacOS};
    use tao::window::{Window, WindowBuilder};
    use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder};
    #[cfg(target_os = "macos")]
    use wry::WebViewBuilderExtDarwin;

    /// Deterministic 16-byte identifier for macOS `WKWebsiteDataStore` profile isolation.
    #[cfg(target_os = "macos")]
    fn profile_uuid(name: &str) -> [u8; 16] {
        let mut h1: u64 = 14695981039346656037;
        let mut h2: u64 = 0xcbf29ce484222325 ^ 0x9e3779b97f4a7c15;
        for b in name.as_bytes() {
            h1 ^= *b as u64;
            h1 = h1.wrapping_mul(1099511628211);
            h2 ^= (*b as u64).wrapping_add(0x51);
            h2 = h2.wrapping_mul(1099511628211);
        }
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&h1.to_be_bytes());
        out[8..].copy_from_slice(&h2.to_be_bytes());
        // RFC 4122 v4/variant bits so WKWebsiteDataStore accepts it as a valid NSUUID.
        out[6] = (out[6] & 0x0f) | 0x40;
        out[8] = (out[8] & 0x3f) | 0x80;
        out
    }

    fn cli_profile() -> Option<String> {
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            if arg == "--profile" {
                return it.next().filter(|s| !s.trim().is_empty());
            }
            if let Some(rest) = arg.strip_prefix("--profile=") {
                if !rest.trim().is_empty() {
                    return Some(rest.to_owned());
                }
            }
        }
        None
    }

    /// Safari's own user agent. WKWebView's default leaves out "Version/… Safari/…", which
    /// Google reads as an embedded browser and may refuse to sign in.
    #[cfg(target_os = "macos")]
    const USER_AGENT: Option<&str> = Some(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) \
         Version/18.5 Safari/605.1.15",
    );
    #[cfg(not(target_os = "macos"))]
    const USER_AGENT: Option<&str> = None;

    /// How long a hidden page script may take.
    const SCRIPT_TIMEOUT: Duration = Duration::from_secs(90);
    /// How long a visible one (a sign-in the person is doing) may take.
    const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

    const DEFAULT_SIZE: (f64, f64) = (480.0, 700.0);
    /// Discord hides its login QR code below 830px width.
    const DISCORD_SIZE: (f64, f64) = (920.0, 700.0);

    #[cfg(target_os = "macos")]
    fn install_edit_menu() {
        use objc2::MainThreadMarker;
        use objc2::sel;
        use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
        use objc2_foundation::NSString;

        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        if app.mainMenu().is_some() {
            return;
        }
        let main = NSMenu::new(mtm);

        let app_item = NSMenuItem::new(mtm);
        let app_menu = NSMenu::new(mtm);
        unsafe {
            app_menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str("Close Window"),
                Some(sel!(performClose:)),
                &NSString::from_str("w"),
            );
            app_menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str("Quit"),
                Some(sel!(terminate:)),
                &NSString::from_str("q"),
            );
        }
        app_item.setSubmenu(Some(&app_menu));
        main.addItem(&app_item);

        let edit_item = NSMenuItem::new(mtm);
        let edit_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Edit"));
        for (title, action, key) in [
            ("Undo", sel!(undo:), "z"),
            ("Redo", sel!(redo:), "Z"),
            ("Cut", sel!(cut:), "x"),
            ("Copy", sel!(copy:), "c"),
            ("Paste", sel!(paste:), "v"),
            ("Select All", sel!(selectAll:), "a"),
        ] {
            unsafe {
                edit_menu.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(title),
                    Some(action),
                    &NSString::from_str(key),
                );
            }
        }
        edit_item.setSubmenu(Some(&edit_menu));
        main.addItem(&edit_item);

        app.setMainMenu(Some(&main));
    }

    fn set_shown(window: &Window, target: &EventLoopWindowTarget<Ev>, visible: bool) {
        #[cfg(target_os = "macos")]
        {
            use objc2::MainThreadMarker;
            use objc2_app_kit::{NSApplication, NSWindow};

            if visible {
                target.set_activation_policy_at_runtime(ActivationPolicy::Regular);
                window.set_visible(true);
                window.set_focus();
                if let Some(mtm) = MainThreadMarker::new() {
                    let ns_win = unsafe { &*(window.ns_window() as *const NSWindow) };
                    ns_win.center();
                    ns_win.makeKeyAndOrderFront(None);
                    ns_win.orderFrontRegardless();
                    let app = NSApplication::sharedApplication(mtm);
                    app.activate();
                }
            } else {
                window.set_visible(false);
                target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = target;
            window.set_visible(visible);
            if visible {
                window.set_focus();
            }
        }
    }

    fn size_for(v: &Value, url: &str) -> (f64, f64) {
        if let (Some(w), Some(h)) = (v["width"].as_f64(), v["height"].as_f64()) {
            return (w, h);
        }
        if url.contains("discord.com") { DISCORD_SIZE } else { DEFAULT_SIZE }
    }

    enum Ev {
        Job(Value),
        Loaded,
        Ipc(String),
        StdinClosed,
    }

    struct Wanted {
        name: String,
        domain: String,
        required: bool,
    }

    enum Job {
        Cookies { wanted: Vec<Wanted>, reveal_at: Option<Instant> },
        Script { js: String, started: Instant, limit: Duration },
    }

    fn reply(v: Value) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    /// The same domain, with or without the leading dot that marks a domain-wide cookie.
    fn domain_matches(have: &str, want: &str) -> bool {
        have.trim_start_matches('.').eq_ignore_ascii_case(want.trim_start_matches('.'))
    }

    fn name_matches(have: &str, want: &str) -> bool {
        match want.strip_suffix('*') {
            Some(prefix) => have.starts_with(prefix),
            None => have == want,
        }
    }

    /// Runs `js` (an expression, maybe a promise) and posts its result back over IPC.
    fn wrap(js: &str) -> String {
        format!(
            "Promise.resolve({js}).then(\
               r => window.ipc.postMessage(JSON.stringify(r ?? null)),\
               e => window.ipc.postMessage(JSON.stringify({{__error: String(e)}})))"
        )
    }

    pub fn run() {
        #[cfg(target_os = "macos")]
        let event_loop = {
            let mut el = EventLoopBuilder::<Ev>::with_user_event().build();
            el.set_activation_policy(ActivationPolicy::Accessory);
            el.set_activate_ignoring_other_apps(false);
            el
        };
        #[cfg(not(target_os = "macos"))]
        let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
        let proxy = event_loop.create_proxy();

        let stdin_proxy = proxy.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    let _ = stdin_proxy.send_event(Ev::Job(v));
                }
            }
            let _ = stdin_proxy.send_event(Ev::StdinClosed);
        });

        let window = WindowBuilder::new()
            .with_title("Sign in")
            .with_inner_size(LogicalSize::new(DEFAULT_SIZE.0, DEFAULT_SIZE.1))
            .with_visible(false)
            .build(&event_loop)
            .expect("window");

        let ipc = proxy.clone();
        let load = proxy.clone();
        let mut builder = WebViewBuilder::new()
            .with_ipc_handler(move |req| {
                let _ = ipc.send_event(Ev::Ipc(req.into_body()));
            })
            .with_on_page_load_handler(move |e, _url| {
                if matches!(e, PageLoadEvent::Finished) {
                    let _ = load.send_event(Ev::Loaded);
                }
            })
            .with_new_window_req_handler(|url, _| {
                if url.starts_with("https://") || url.starts_with("http://") {
                    NewWindowResponse::Allow
                } else {
                    NewWindowResponse::Deny
                }
            });
        if let Some(ua) = USER_AGENT {
            builder = builder.with_user_agent(ua);
        }
        #[cfg(target_os = "macos")]
        if let Some(profile) = cli_profile() {
            builder = builder.with_data_store_identifier(profile_uuid(&profile));
        }
        let webview = match builder.build(&window) {
            Ok(w) => w,
            Err(e) => {
                reply(json!({"error": format!("couldn't open the sign-in window: {e}")}));
                return;
            }
        };

        let mut job: Option<Job> = None;
        event_loop.run(move |event, target, flow| {
            *flow = match &job {
                Some(_) => ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(800)),
                None => ControlFlow::Wait,
            };
            match event {
                Event::NewEvents(StartCause::Init) => {
                    #[cfg(target_os = "macos")]
                    install_edit_menu();
                }
                Event::UserEvent(Ev::Job(v)) => {
                    let url = v["url"].as_str().unwrap_or_default().to_owned();
                    let visible = v["visible"].as_bool().unwrap_or(false);
                    if !url.is_empty() {
                        let (w, h) = size_for(&v, &url);
                        window.set_inner_size(LogicalSize::new(w, h));
                    }
                    // A session picked up from the person's own browser, put in place first.
                    for c in v["set_cookies"].as_array().into_iter().flatten() {
                        let (Some(name), Some(value), Some(domain)) =
                            (c["name"].as_str(), c["value"].as_str(), c["domain"].as_str())
                        else {
                            continue;
                        };
                        let cookie = wry::cookie::Cookie::build((name.to_owned(), value.to_owned()))
                            .domain(domain.to_owned())
                            .path("/")
                            .secure(true)
                            .http_only(true)
                            .build();
                        let _ = webview.set_cookie(&cookie);
                    }
                    if let Some(js) = v["extract_js"].as_str().filter(|s| !s.trim().is_empty()) {
                        let js = js.trim().trim_end_matches(';').to_owned();
                        let limit = if visible { SIGN_IN_TIMEOUT } else { SCRIPT_TIMEOUT };
                        if url.is_empty() {
                            let _ = webview.evaluate_script(&wrap(&js));
                        }
                        job = Some(Job::Script { js, started: Instant::now(), limit });
                        window.set_title(v["title"].as_str().unwrap_or("Sign in"));
                        set_shown(&window, target, visible);
                    } else {
                        let wanted = v["cookies"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| Wanted {
                                name: c["name"].as_str().unwrap_or_default().to_owned(),
                                domain: c["domain"].as_str().unwrap_or_default().to_owned(),
                                required: c["required"].as_bool().unwrap_or(true),
                            })
                            .collect();
                        // When `visible: false` (e.g. messages.google.com/web/config), keep the
                        // window hidden for 2.5s so an already-signed-in session grabs cookies
                        // silently without flashing raw JSON, and only reveal it if the user
                        // actually needs to sign in.
                        let reveal_at = (!visible).then(|| Instant::now() + Duration::from_millis(2500));
                        job = Some(Job::Cookies { wanted, reveal_at });
                        window.set_title(v["title"].as_str().unwrap_or("Sign in"));
                        set_shown(&window, target, visible);
                    }
                    if !url.is_empty() && webview.load_url(&url).is_err() {
                        job = None;
                        set_shown(&window, target, false);
                        reply(json!({"error": "couldn't open the sign-in page"}));
                    }
                }
                Event::UserEvent(Ev::Loaded) => {
                    // Run the script on every finished load: it waits itself until it is on the
                    // right page, and only the first answer counts.
                    if let Some(Job::Script { js, .. }) = &job {
                        let _ = webview.evaluate_script(&wrap(js));
                    }
                }
                Event::UserEvent(Ev::Ipc(body)) => {
                    if let Some(Job::Script { .. }) = &job {
                        job = None;
                        set_shown(&window, target, false);
                        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                        match v {
                            Value::Object(m) if m.contains_key("__error") => {
                                reply(json!({"error": m["__error"]}));
                            }
                            Value::Object(m) => reply(json!({"values": m})),
                            _ => reply(json!({"error": "the page check gave no answer"})),
                        }
                    }
                }
                Event::NewEvents(StartCause::ResumeTimeReached { .. }) => match &mut job {
                    Some(Job::Cookies { wanted, reveal_at }) => {
                        let Ok(all) = webview.cookies() else { return };
                        let mut found = Map::new();
                        let mut ok = true;
                        for w in wanted.iter() {
                            let mut hit = false;
                            for c in all.iter().filter(|c| {
                                name_matches(c.name(), &w.name)
                                    && domain_matches(c.domain().unwrap_or_default(), &w.domain)
                            }) {
                                found.insert(c.name().to_owned(), Value::String(c.value().to_owned()));
                                hit = true;
                            }
                            if w.required && !hit {
                                ok = false;
                            }
                        }
                        if ok {
                            job = None;
                            set_shown(&window, target, false);
                            reply(json!({"cookies": found}));
                        } else if let Some(at) = *reveal_at
                            && Instant::now() >= at
                        {
                            *reveal_at = None;
                            set_shown(&window, target, true);
                        }
                    }
                    Some(Job::Script { started, limit, .. }) if started.elapsed() > *limit => {
                        job = None;
                        set_shown(&window, target, false);
                        reply(json!({"error": "the page check timed out"}));
                    }
                    _ => {}
                },
                Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                    set_shown(&window, target, false);
                    if job.take().is_some() {
                        reply(json!({"error": "closed"}));
                    }
                }
                Event::UserEvent(Ev::StdinClosed) => *flow = ControlFlow::Exit,
                _ => {}
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::domain_matches;

        #[test]
        fn domains() {
            assert!(domain_matches(".google.com", ".google.com"));
            assert!(domain_matches("google.com", ".google.com"));
            assert!(domain_matches("messages.google.com", "messages.google.com"));
            assert!(!domain_matches(".google.com", "messages.google.com"));
            assert!(!domain_matches("accounts.google.com", ".google.com"));
        }
    }
}
