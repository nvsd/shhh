//! Shhh without the window. Same database, keychain and code paths as the app.
//!
//! ```text
//! shhh-cli status | doctor | logs [n]
//! shhh-cli add <gmail|discord|messages|claude|openai|gemini|sandbox>
//! shhh-cli remove <account> [--delete-data]
//! shhh-cli sync [seconds]                 stay connected, print what changes
//! shhh-cli inbox [--unread] [--channel c] [n]
//! shhh-cli read <thread> [n] [--mark-read]
//! shhh-cli send <thread> <text…>
//! shhh-cli retry <local-id> | older <thread> | mark-read <thread> | pin <thread> | unpin <thread>
//! shhh-cli search <text…>
//! shhh-cli ask <question…> | draft <thread> [instruction…] | summarise <thread>
//! shhh-cli chat <claude|openai|gemini> <text…>
//! shhh-cli sandbox say <thread> <text…>
//! shhh-cli tool <plugin> <tool> [json]     run a built-in plugin's tool (discord, gmail, google-messages, google-home)
//! shhh-cli mcp                            serve all of this over MCP (stdio)
//! shhh-cli google-home [sign-out]          sign in to Google Home (or forget it)
//! ```
//!
//! `--json` prints the raw result instead of text, for scripts.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::time::Duration;

use serde_json::{Value, json};
use shhh_app::ops::{self, Ops};
use shhh_app::{backend, logs, mcp};
use shhh_core::{LoginInput, LoginStep, relative_label};

const USAGE: &str = "usage: shhh-cli [--json] <command>
  status | doctor | logs [n] | update [--check] [--force]
  add <gmail|discord|messages|claude|claude-projects|gemini-ultra|openai|gemini|claude-code|codex|chatgpt-history|sandbox> | remove <account> [--delete-data]
  sync [seconds]
  inbox [--unread] [--channel email|discord|gmessages|fi|ai|other] [n]
  read <thread> [n] [--mark-read] | send <thread> <text> | retry <local-id>
  older <thread> | mark-read <thread> | pin <thread> | unpin <thread>
  search <text> | ask <question> | draft <thread> [instruction] | summarise <thread>
  chat <claude|openai|gemini> <text>
  sandbox say <thread> <text>
  plugins                      MCP and script plugins that are on, and their tools
  tool <plugin> <tool> [json]   run a plugin's tool (built-in, MCP or script)
  google-home [sign-out]  sign in to Google Home in a window (or forget the sign-in)
  mcp [--sandbox]      MCP server on stdio; drives the running app when it's open.
                       --sandbox uses ./.shhh-dev (or SHHH_DATA_DIR) instead of the real data";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let json = take_flag(&mut args, "--json");
    let serving = args.first().map(String::as_str) == Some("mcp");
    if serving && take_flag(&mut args, "--sandbox") && std::env::var_os("SHHH_DATA_DIR").is_none() {
        // Before logging and the runtime start, so nothing else reads the environment yet.
        unsafe { std::env::set_var("SHHH_DATA_DIR", ".shhh-dev") };
    }
    logs::init(!serving);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    if let Err(e) = rt.block_on(run(args, json)) {
        if json {
            println!("{}", serde_json::json!({"error": e}));
        } else {
            eprintln!("{e}");
        }
        std::process::exit(1);
    }
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

fn take_option(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let i = args.iter().position(|a| a == flag)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

async fn run(mut args: Vec<String>, json: bool) -> Result<(), String> {
    if args.is_empty() || args[0] == "help" || args[0] == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    let cmd = args.remove(0);
    if cmd == "logs" {
        println!("{}", logs::tail(args.first().and_then(|n| n.parse().ok()).unwrap_or(60)));
        return Ok(());
    }
    if cmd == "update" {
        let check_only = take_flag(&mut args, "--check");
        let force = take_flag(&mut args, "--force");
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // A build from source would be replaced by the GitHub release: only check, unless forced.
        let source_build = !force && !shhh_app::updater::updates_itself(&exe);
        let check_only = check_only || source_build;
        let outcome = shhh_app::updater::check_and_install(
            &backend::data_dir(),
            &shhh_app::updater::update_url(),
            &exe,
            check_only,
            force,
        )
        .await?;
        if json {
            println!("{}", serde_json::to_string_pretty(&outcome).unwrap_or_default());
        } else {
            match outcome {
                shhh_app::updater::UpdateOutcome::Disabled => println!("Auto-updates disabled (SHHH_NO_AUTO_UPDATE=1)."),
                shhh_app::updater::UpdateOutcome::UpToDate { current } => println!("Shhh {current} is up to date."),
                shhh_app::updater::UpdateOutcome::Available { current, latest, asset } => {
                    println!("Update available: {current} -> {latest} ({asset})");
                    if source_build {
                        println!("This is a build from source, so it was left alone. Pass --force to replace it.");
                    }
                }
                shhh_app::updater::UpdateOutcome::Updated { from, to, target } => {
                    println!("Updated Shhh {from} -> {to} ({target})");
                }
            }
        }
        return Ok(());
    }
    if cmd == "mcp" {
        // The app is open on this data folder: drive it instead of starting a second engine.
        if let Some(done) = mcp::proxy_to_app().await {
            // Exit outright: the stdin reader is a blocking thread the runtime would wait on.
            if let Err(e) = done {
                eprintln!("{e}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
    }
    // Removing while the app is open goes through the app, or the app would keep (and save
    // again) the account it is running.
    if cmd == "remove" && let Some(account) = args.iter().find(|a| !a.starts_with("--")).cloned() {
        let delete = args.iter().any(|a| a == "--delete-data");
        if let Some(r) = mcp::call_app("remove_account", serde_json::json!({"account": account, "delete_data": delete})).await {
            let v = r?;
            if json {
                println!("{v}");
            } else {
                println!("Removed {account} in the open app.");
            }
            return Ok(());
        }
    }
    shhh_app::updater::spawn_cli_check();
    // Commands that talk to networks start the accounts; the rest only read the database.
    let live = matches!(cmd.as_str(), "sync" | "add" | "send" | "chat" | "older" | "mark-read" | "retry" | "mcp" | "tool");
    if live && cmd != "mcp" && !json && let Some(p) = shhh_app::presence::read(&backend::data_dir()) {
        eprintln!(
            "note: the Shhh app is open (pid {}), so this connects a second copy of your accounts; \
             quit the app first if a network complains about two sessions",
            p.pid
        );
    }
    let engine = backend::start(live).await.map_err(|e| e.to_string())?;
    if !json && cmd != "mcp" && !backend::KeychainSecrets::default().is_persistent() {
        eprintln!("note: no system keychain here, so sign-ins last only for this run");
    }
    let ops = Ops::new(engine.clone());
    let result = command(&ops, &cmd, args, json).await;
    // Let queued writes land and close the database before the process exits.
    engine.close().await;
    result
}

async fn command(o: &Ops, cmd: &str, mut args: Vec<String>, json: bool) -> Result<(), String> {
    let wait = Duration::from_secs(60);
    match cmd {
        "mcp" => return mcp::serve(Ops::new(o.engine.clone())).await,
        "sync" => return sync(o, args.first().and_then(|s| s.parse().ok()), json).await,
        _ => {}
    }
    let mark = take_flag(&mut args, "--mark-read");
    let delete = take_flag(&mut args, "--delete-data");
    let unread = take_flag(&mut args, "--unread");
    let channel = take_option(&mut args, "--channel");
    let arg = |i: usize, what: &str| args.get(i).cloned().ok_or_else(|| format!("{cmd}: which {what}?"));
    let rest = |from: usize| args.get(from..).map(|a| a.join(" ")).unwrap_or_default();
    let out = match cmd {
        "add" => return add(o, &arg(0, "network")?, json).await,
        "status" => o.status().await?,
        "doctor" => o.doctor().await?,
        "accounts" => o.accounts().await?,
        "remove" => o.remove(&arg(0, "account")?, delete).await?,
        "inbox" => {
            let limit = args.iter().find_map(|s| s.parse().ok()).unwrap_or(30);
            o.inbox(unread, channel.as_deref(), "", limit).await?
        }
        "read" => o.read(&arg(0, "thread")?, args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30), mark).await?,
        "send" => o.send(&arg(0, "thread")?, &rest(1), None, wait).await?,
        "retry" => o.retry(&arg(0, "message (local id)")?).await?,
        "older" => o.backfill(&arg(0, "thread")?, 50).await?,
        "mark-read" => o.mark_read(&arg(0, "thread")?).await?,
        "pin" => o.pin(&arg(0, "thread")?, true).await?,
        "unpin" => o.pin(&arg(0, "thread")?, false).await?,
        "search" => o.search(&rest(0), 30).await?,
        "ask" => o.ask(&rest(0), None).await?,
        "draft" => {
            let instruction = rest(1);
            o.draft(&arg(0, "thread")?, Some(instruction.as_str()).filter(|s| !s.is_empty()), None).await?
        }
        "summarise" | "summarize" => o.summarise(&arg(0, "thread")?, None).await?,
        "chat" => o.chat(&arg(0, "AI")?, &rest(1), Duration::from_secs(120)).await?,
        "google-home" if args.first().map(String::as_str) == Some("sign-out") => {
            shhh_google_home::sign_out(&o.engine).await?;
            json!({"signed_out": true})
        }
        "google-home" => {
            println!("Sign in to your Google account in the window that opens…");
            json!({"devices": shhh_google_home::sign_in(&o.engine).await?})
        }
        "plugins" => {
            shhh_app::plugins::warm().await;
            shhh_app::plugins::list()
        }
        "tool" => tool(o, &arg(0, "plugin")?, &arg(1, "tool")?, args.get(2).map(String::as_str)).await?,
        "sandbox" if args.first().map(String::as_str) == Some("say") => o.sandbox_say(&arg(1, "thread")?, &rest(2), None).await?,
        _ => return Err(USAGE.into()),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    } else {
        print_human(cmd, &out);
    }
    Ok(())
}

/// Runs one tool of a built-in plugin, the way the assistant would call it.
async fn tool(o: &Ops, plugin: &str, name: &str, input: Option<&str>) -> Result<Value, String> {
    let input: Value = match input {
        Some(text) => serde_json::from_str(text).map_err(|e| format!("tool input: {e}"))?,
        None => json!({}),
    };
    let raw = match plugin {
        "discord" => {
            let out = shhh_discord::plugin::call(&o.engine, name, &input).await.map_err(|e| e.to_string())?;
            return Ok(*out);
        }
        "google-home" => return shhh_google_home::plugin::call(&o.engine, name, &input).await,
        "gmail" => shhh_gmail::plugin::call(&o.engine, name, &input).await.map_err(|e| e.to_string())?,
        "google-messages" => shhh_gm::plugin::call(&o.engine, name, &input).await.map_err(|e| e.to_string())?,
        // Any other plugin's tools run through the plugin host (MCP and script plugins).
        other => {
            let full = format!("{}__{}", other.replace('-', "_"), name);
            shhh_app::plugins::warm().await;
            return match shhh_app::plugins::call(&full, &input).await {
                Some(answer) => answer,
                None => Err(format!("no plugin tool {full}; `shhh-cli plugins` lists them")),
            };
        }
    };
    serde_json::from_str(raw.get()).map_err(|e| e.to_string())
}

async fn add(o: &Ops, network: &str, json: bool) -> Result<(), String> {
    let (channel, variant) = ops::network(network)?;
    backend::note_added(channel, variant);
    let mut flow = o.engine.login(channel, variant).map_err(|e| e.to_string())?;
    let mut input = None;
    let mut web: Option<shhh_app::web_window::WebWindow> = None;
    loop {
        let step = flow.next(input.take()).await;
        if json {
            println!("{}", ops::step_json(&step));
        }
        match step {
            LoginStep::OpenBrowser { url } => {
                if !shhh_sync::oauth::open_in_browser(&url) {
                    println!("Open this in your browser:\n{url}");
                } else if !json {
                    println!("Finish signing in in your browser…");
                }
            }
            LoginStep::ShowQr { data, hint } if !json => {
                print_qr(&data);
                println!("{hint}");
            }
            LoginStep::Confirming { who } if !json => println!("Scanned by {who}. Confirm on your phone…"),
            LoginStep::ConfirmEmoji { emoji } if !json => println!("On your phone, tap {emoji}"),
            LoginStep::WebSignIn { url, cookies, extract_js, local_storage, visible }
                if cfg!(any(target_os = "macos", windows)) && shhh_app::web_window::locate().is_some() =>
            {
                if !cookies.is_empty() {
                    let found = shhh_sync::browser_sign_in::sign_in(&shhh_app::backend::data_dir(), &url, &cookies, |b| {
                        if !json {
                            println!("Sign in at {url} in {}; Shhh picks it up from there…", b.as_deref().unwrap_or("your browser"));
                        }
                    })
                    .await?;
                    if let shhh_sync::browser_sign_in::Outcome::Found { browser, cookies } = found {
                        if !json {
                            println!("Using your {browser} session.");
                        }
                        input = Some(LoginInput::Cookies(cookies));
                        continue;
                    }
                } else if !local_storage.is_empty() {
                    // Discord's token: read it from a readable browser without opening a tab.
                    // Discord clears the token while a tab is open, so closing the tab lets
                    // Shhh pick up an existing session; otherwise we fall back to the window.
                    if !json {
                        println!("Checking your browser for an existing Discord session…");
                    }
                    match shhh_sync::browser_sign_in::pick_up_storage(&shhh_app::backend::data_dir(), &url, &local_storage).await? {
                        shhh_sync::browser_sign_in::Outcome::Found { browser, cookies } => {
                            if !json {
                                println!("Using your {browser} Discord session.");
                            }
                            input = Some(LoginInput::Cookies(cookies));
                            continue;
                        }
                        shhh_sync::browser_sign_in::Outcome::Unavailable => {}
                    }
                }
                let title = shhh_sync::browser_sign_in::sign_in_title(&url);
                if web.is_none() {
                    web = Some(shhh_app::web_window::WebWindow::open()?);
                    if !json {
                        println!("{title} in the window that opened…");
                    }
                }
                let map = web.as_mut().expect("opened").ask(&title, &url, &cookies, extract_js.as_deref(), visible).await?;
                input = Some(LoginInput::Cookies(map));
                continue;
            }
            LoginStep::WebSignIn { url, cookies, extract_js, .. } => {
                // The app opens a sign-in window and reads these itself. Here, sign in with a
                // browser and paste them.
                if extract_js.is_some() {
                    println!("Google wants a BotGuard check that needs the app's sign-in window.");
                    println!("Open {url}, run the page check, and paste its token (or leave empty):");
                    let token = prompt("token: ");
                    input = Some(LoginInput::Cookies(BTreeMap::from([("botguard_token".into(), token)])));
                    continue;
                }
                println!("Sign in at {url} (Firefox works best), then paste the Cookie header");
                println!(
                    "from any messages.google.com request in the network tab. Needed: {}",
                    cookies.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
                );
                input = Some(LoginInput::Cookies(parse_cookies(&prompt("cookie: "))));
            }
            LoginStep::AskSecret { label, hint, url } => {
                println!("{hint}");
                if let Some(u) = url {
                    println!("{u}");
                }
                input = Some(LoginInput::Secret(prompt(&format!("{label}: "))));
            }
            LoginStep::Done(acct) => {
                if !json {
                    println!("Added {} ({}). `shhh-cli sync` keeps it connected.", acct.label, acct.handle);
                }
                // Give the first sync a moment so `inbox` right after has something.
                let _ = o.events(3, 1000).await;
                return Ok(());
            }
            LoginStep::Failed { reason } => return Err(reason),
            _ => {}
        }
    }
}

async fn sync(o: &Ops, seconds: Option<u64>, json: bool) -> Result<(), String> {
    if !json {
        println!("Syncing. Ctrl-C to stop.");
    }
    let until = seconds.map(|s| tokio::time::Instant::now() + Duration::from_secs(s));
    loop {
        let chunk = match until {
            Some(t) => t.saturating_duration_since(tokio::time::Instant::now()).as_secs().min(5),
            None => 5,
        };
        if chunk == 0 {
            return Ok(());
        }
        let batch = tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            b = o.events(chunk, 10_000) => b?,
        };
        let quiet = ["accounts", "threads", "gone", "new_messages", "typing"]
            .iter()
            .all(|k| batch[k].as_array().is_none_or(|a| a.is_empty()));
        if quiet {
            continue;
        }
        if json {
            println!("{batch}");
            continue;
        }
        for a in batch["accounts"].as_array().into_iter().flatten() {
            let detail = a["detail"].as_str().map(|d| format!(" ({d})")).unwrap_or_default();
            println!("{} is {}{detail}", s(a, "id"), s(a, "state"));
        }
        for m in batch["new_messages"].as_array().into_iter().flatten() {
            println!("new  {}  {}: {}", s(m, "thread"), s(m, "sender"), one_line(s(m, "text"), 80));
        }
        for t in batch["typing"].as_array().into_iter().flatten() {
            println!("…    {}  {} is typing", s(t, "thread"), s(t, "who"));
        }
        let n = batch["threads"].as_array().map_or(0, Vec::len);
        if n > 0 && batch["new_messages"].as_array().is_none_or(|a| a.is_empty()) {
            println!("{n} thread(s) updated");
        }
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

fn print_human(cmd: &str, out: &Value) {
    let now = shhh_core::now_unix();
    let ago = |v: &Value| relative_label(v.as_u64().unwrap_or(0), now);
    match cmd {
        "status" => {
            println!("data: {}", s(out, "data_dir"));
            println!("{}", app_line(&out["app"]));
            let accounts = out["accounts"].as_array().cloned().unwrap_or_default();
            if accounts.is_empty() {
                println!("No accounts yet. Try: shhh-cli add sandbox   (or gmail, discord, messages, claude)");
            }
            for a in &accounts {
                let detail = a["detail"].as_str().map(|d| format!(" ({d})")).unwrap_or_default();
                println!(
                    "{:<34} {:<14} {:>4} threads {:>4} unread {:>6} msgs  {}",
                    s(a, "id"),
                    format!("{}{detail}", s(a, "state")),
                    a["threads"],
                    a["unread_threads"],
                    a["messages"],
                    s(a, "handle")
                );
            }
            for m in out["outbox"].as_array().into_iter().flatten() {
                println!(
                    "outbox {:<8} {} attempt {}  {}: {}",
                    s(m, "state"),
                    s(m, "local_id"),
                    m["attempts"],
                    s(m, "thread"),
                    one_line(s(m, "body"), 50)
                );
            }
        }
        "accounts" => {
            if shhh_app::presence::read(&backend::data_dir()).is_none() {
                println!("{}", app_line(&json!({"running": false})));
            }
            for a in out.as_array().into_iter().flatten() {
                println!("{:<34} {:<10} {:<28} {}", s(a, "id"), s(a, "channel"), s(a, "handle"), s(a, "state"));
            }
        }
        "inbox" => {
            for t in out.as_array().into_iter().flatten() {
                let unread = t["unread"].as_u64().filter(|u| *u > 0).map(|u| format!("({u})")).unwrap_or_default();
                let you = if t["preview_from_me"].as_bool() == Some(true) { "You: " } else { "" };
                println!(
                    "{:<8} {:<9} {:<28} {:>5} {}\n         {}{}",
                    ago(&t["last_activity"]),
                    s(t, "channel"),
                    one_line(s(t, "title"), 28),
                    unread,
                    s(t, "id"),
                    you,
                    one_line(s(t, "preview"), 90)
                );
            }
        }
        "read" => {
            let t = &out["thread"];
            println!("{} · {} · {}", s(t, "title"), s(t, "channel"), s(t, "subtitle"));
            for m in out["messages"].as_array().into_iter().flatten() {
                let status = match s(m, "status") {
                    "failed" => format!("  [failed: {}]  (retry {})", s(m, "error"), s(m, "local_id")),
                    "pending" => "  [sending]".into(),
                    _ => String::new(),
                };
                println!("{:<8} {}: {}{status}", ago(&m["sent_at"]), s(m, "sender"), s(m, "text"));
            }
        }
        "search" => {
            for h in out.as_array().into_iter().flatten() {
                println!(
                    "{:<8} {:<9} {} · {}: {}\n         {}",
                    ago(&h["sent_at"]),
                    s(h, "channel"),
                    s(h, "thread_title"),
                    s(h, "sender"),
                    one_line(s(h, "snippet"), 80),
                    s(h, "thread")
                );
            }
        }
        "send" => match s(out, "status") {
            "failed" => println!("Not sent: {}", s(out, "error")),
            "pending" => println!("Still sending; it stays queued and goes out next time Shhh runs."),
            st => println!("Sent ({st})."),
        },
        "google-home" if out["signed_out"] == true => println!("Forgot Google Home. To revoke the sign-in itself, sign out of your other sessions in your Google account."),
        "google-home" => println!("Google Home is connected: {} devices. Voice tasks can control them now.", out["devices"]),
        "ask" => println!("{}", s(out, "answer")),
        "draft" => println!("{}", s(out, "draft")),
        "summarise" | "summarize" => println!("{}", s(out, "summary")),
        "chat" => println!("{}: {}\n\n(thread {})", s(out, "from"), s(out, "reply"), s(out, "thread")),
        "older" => println!("{}", if out["more"].as_bool() == Some(true) { "Loaded; there's more." } else { "Loaded; that's everything." }),
        _ => println!("{}", serde_json::to_string_pretty(out).unwrap_or_default()),
    }
}

/// Who the account states below come from.
fn app_line(app: &Value) -> String {
    match (app["running"].as_bool(), s(app, "by")) {
        (Some(true), "app") => format!("app: open (pid {}, Shhh {}), states are live", app["pid"], s(app, "version")),
        (Some(true), _) => "app: not open; this command is running the accounts itself".into(),
        _ => "app: not open, so nothing is connected (open Shhh, or run `shhh-cli sync`)".into(),
    }
}

fn prompt(label: &str) -> String {
    print!("{label}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.trim().to_owned()
}

/// `a=1; b=2` (a Cookie header) into a map.
fn parse_cookies(raw: &str) -> BTreeMap<String, String> {
    raw.trim_start_matches("Cookie:")
        .trim_start_matches("cookie:")
        .split(';')
        .filter_map(|p| {
            let (k, v) = p.trim().split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect()
}

fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max - 1).collect::<String>())
    } else {
        flat
    }
}

fn print_qr(data: &str) {
    match qrcode::QrCode::new(data.as_bytes()) {
        Ok(code) => {
            let s = code
                .render::<qrcode::render::unicode::Dense1x2>()
                .dark_color(qrcode::render::unicode::Dense1x2::Light)
                .light_color(qrcode::render::unicode::Dense1x2::Dark)
                .quiet_zone(true)
                .build();
            println!("{s}");
        }
        Err(_) => println!("{data}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_parse() {
        let m = parse_cookies("Cookie: SID=abc; OSID=x=y; HSID=1");
        assert_eq!(m["SID"], "abc");
        assert_eq!(m["OSID"], "x=y");
        assert_eq!(m.len(), 3);
    }

    #[test]
    fn options() {
        let mut a: Vec<String> = ["inbox", "--channel", "email", "5"].iter().map(|s| s.to_string()).collect();
        assert_eq!(take_option(&mut a, "--channel").as_deref(), Some("email"));
        assert_eq!(a, vec!["inbox", "5"]);
    }
}
