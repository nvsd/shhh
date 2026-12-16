//! Shhh without the window: sign in, sync, read, send and search from a terminal. Uses the same
//! database and keychain as the app, so anything set up here shows up there.
//!
//! ```text
//! shhh-cli accounts
//! shhh-cli add gmail | discord | messages | claude | openai | gemini
//! shhh-cli remove <account-id> [--delete-data]
//! shhh-cli sync [seconds]
//! shhh-cli inbox [--unread] [count]
//! shhh-cli read <thread-id> [count]
//! shhh-cli send <thread-id> <text…>
//! shhh-cli search <text…>
//! shhh-cli ask <question…>
//! shhh-cli chat <claude|openai|gemini> <text…>
//! ```

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::time::Duration;

use shhh_ai::Provider;
use shhh_app::backend;
use shhh_core::model::MessageStatus;
use shhh_core::{AccountId, Channel, LoginInput, LoginStep, MessageId, ThreadId, ThreadKind, relative_label};
use shhh_sync::{EngineHandle, InboxQuery};

type Res = Result<(), String>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    if let Err(e) = rt.block_on(run(args)) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

const USAGE: &str = "usage: shhh-cli <accounts | add <gmail|discord|messages|claude|openai|gemini> | remove <id> \
                     | sync [seconds] | inbox [--unread] [n] | read <thread> [n] | send <thread> <text> \
                     | search <text> | ask <question> | chat <provider> <text>>";

async fn run(args: Vec<String>) -> Res {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(USAGE.into());
    };
    let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
    let keychain = backend::KeychainSecrets::default();
    if !keychain.is_persistent() {
        eprintln!("note: no system keychain here, so sign-ins last only for this run");
    }
    // Only `sync`, `send` and `chat` need connections; the rest read the database.
    let live = matches!(cmd, "sync" | "add" | "send" | "chat");
    let engine = backend::start(live).await.map_err(|e| e.to_string())?;
    let result = match cmd {
        "accounts" => accounts(&engine).await,
        "add" => add(&engine, rest.first().copied().unwrap_or_default()).await,
        "remove" => remove(&engine, &rest).await,
        "sync" => sync(&engine, rest.first().and_then(|s| s.parse().ok())).await,
        "inbox" => inbox(&engine, &rest).await,
        "read" => read(&engine, &rest).await,
        "send" => send(&engine, &rest).await,
        "search" => search(&engine, &rest.join(" ")).await,
        "ask" => ask(&engine, &rest.join(" ")).await,
        "chat" => chat(&engine, &rest).await,
        _ => Err(USAGE.into()),
    };
    engine.shutdown();
    result
}

async fn accounts(engine: &EngineHandle) -> Res {
    let list = engine.accounts().await.map_err(|e| e.to_string())?;
    if list.is_empty() {
        println!("No accounts yet. Try: shhh-cli add gmail");
    }
    for a in list {
        println!("{:<40} {:<16} {:<28} {}", a.id.as_str(), a.channel.name(), a.handle, a.state.key());
    }
    Ok(())
}

async fn add(engine: &EngineHandle, what: &str) -> Res {
    let (channel, variant) = match what {
        "gmail" | "email" => (Channel::Email, None),
        "discord" => (Channel::Discord, None),
        "messages" | "gm" | "fi" => (Channel::GoogleMessages, None),
        p => match Provider::from_key(if p == "chatgpt" { "openai" } else { p }) {
            Some(p) => (Channel::Ai, Some(p.key())),
            None => return Err("add what? gmail, discord, messages, claude, openai or gemini".into()),
        },
    };
    let mut flow = engine.login(channel, variant).map_err(|e| e.to_string())?;
    let mut input = None;
    loop {
        let step = flow.next(input.take()).await;
        match step {
            LoginStep::OpenBrowser { url } => {
                if !shhh_sync::oauth::open_in_browser(&url) {
                    println!("Open this in your browser:\n{url}");
                } else {
                    println!("Finish signing in in your browser…");
                }
            }
            LoginStep::ShowQr { data, hint } => {
                print_qr(&data);
                println!("{hint}");
            }
            LoginStep::Confirming { who } => println!("Scanned by {who}. Confirm on your phone…"),
            LoginStep::ConfirmEmoji { emoji } => println!("On your phone, tap {emoji}"),
            LoginStep::WebSignIn { url, cookies, extract_js } => {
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
                let raw = prompt("cookie: ");
                input = Some(LoginInput::Cookies(parse_cookies(&raw)));
            }
            LoginStep::AskSecret { label, hint, url } => {
                println!("{hint}");
                if let Some(u) = url {
                    println!("{u}");
                }
                input = Some(LoginInput::Secret(prompt(&format!("{label}: "))));
            }
            LoginStep::Done(acct) => {
                println!("Added {} ({}). Syncing in the background with `shhh-cli sync`.", acct.label, acct.handle);
                return Ok(());
            }
            LoginStep::Failed { reason } => return Err(reason),
        }
    }
}

async fn remove(engine: &EngineHandle, rest: &[&str]) -> Res {
    let id = rest.first().ok_or("remove which account? see `shhh-cli accounts`")?;
    let delete = rest.contains(&"--delete-data");
    engine
        .remove_account(&AccountId(id.to_string()), delete)
        .await
        .map_err(|e| e.to_string())?;
    println!("Removed {id}{}", if delete { " and its messages" } else { "" });
    Ok(())
}

async fn sync(engine: &EngineHandle, seconds: Option<u64>) -> Res {
    let mut changes = engine.subscribe();
    println!("Syncing. Ctrl-C to stop.");
    let until = seconds.map(|s| tokio::time::Instant::now() + Duration::from_secs(s));
    loop {
        let next = async {
            match until {
                Some(t) => tokio::time::timeout_at(t, changes.recv()).await.ok(),
                None => Some(changes.recv().await),
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            c = next => match c {
                None => return Ok(()),
                Some(Ok(c)) => {
                    for a in &c.accounts {
                        if let Ok(list) = engine.accounts().await
                            && let Some(acct) = list.iter().find(|x| &x.id == a) {
                                let detail = acct.state.detail().map(|d| format!(" ({d})")).unwrap_or_default();
                                println!("{} is {}{detail}", acct.id.as_str(), acct.state.key());
                            }
                    }
                    for m in c.fresh.clone() {
                        if let Some(msg) = engine.query(move |s| s.message(&m).ok().flatten()).await {
                            println!("new  {}  {}: {}", msg.thread.as_str(), msg.sender_name, one_line(&msg.text, 80));
                        }
                    }
                    if !c.threads.is_empty() && c.fresh.is_empty() {
                        println!("{} thread(s) updated", c.threads.len());
                    }
                }
                Some(Err(_)) => {}
            }
        }
    }
}

async fn inbox(engine: &EngineHandle, rest: &[&str]) -> Res {
    let unread_only = rest.contains(&"--unread");
    let limit = rest.iter().find_map(|s| s.parse().ok()).unwrap_or(30);
    let rows = engine
        .query(move |s| s.inbox(&InboxQuery { unread_only, limit, ..Default::default() }))
        .await
        .map_err(|e| e.to_string())?;
    let now = shhh_core::now_unix();
    for t in rows {
        let unread = if t.unread > 0 { format!("({})", t.unread) } else { String::new() };
        println!(
            "{:<8} {:<16} {:<28} {:>5} {}\n         {}",
            relative_label(t.last_activity, now),
            t.channel.short_name(),
            one_line(&t.title, 28),
            unread,
            t.id.as_str(),
            one_line(&format!("{}{}", if t.preview_from_me { "You: " } else { "" }, t.preview), 90),
        );
    }
    Ok(())
}

async fn read(engine: &EngineHandle, rest: &[&str]) -> Res {
    let id = ThreadId(rest.first().ok_or("read which thread? see `shhh-cli inbox`")?.to_string());
    let limit = rest.get(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let tid = id.clone();
    let msgs = engine.query(move |s| s.messages(&tid, None, limit)).await.map_err(|e| e.to_string())?;
    let now = shhh_core::now_unix();
    for m in &msgs {
        let who = if m.from_me { "You" } else { m.sender_name.as_str() };
        let status = match &m.status {
            MessageStatus::Failed(why) => format!("  [failed: {why}]"),
            MessageStatus::Pending => "  [sending]".into(),
            _ => String::new(),
        };
        println!("{:<8} {who}: {}{status}", relative_label(m.sent_at, now), m.text);
    }
    engine.mark_read(&id).await.map_err(|e| e.to_string())?;
    Ok(())
}

async fn send(engine: &EngineHandle, rest: &[&str]) -> Res {
    let (Some(thread), true) = (rest.first(), rest.len() > 1) else {
        return Err("send <thread-id> <text>".into());
    };
    let id = engine
        .send(&ThreadId(thread.to_string()), &rest[1..].join(" "), None)
        .await
        .map_err(|e| e.to_string())?;
    wait_sent(engine, id).await
}

async fn wait_sent(engine: &EngineHandle, id: MessageId) -> Res {
    for _ in 0..120 {
        let m = id.clone();
        let status = engine.query(move |s| s.message(&m).ok().flatten().map(|m| m.status)).await;
        match status {
            Some(MessageStatus::Pending) | None => tokio::time::sleep(Duration::from_millis(500)).await,
            Some(MessageStatus::Failed(why)) => return Err(format!("Not sent: {why}")),
            Some(_) => {
                println!("Sent.");
                return Ok(());
            }
        }
    }
    Err("Still sending after a minute; it stays queued and goes out next time Shhh runs.".into())
}

async fn search(engine: &EngineHandle, text: &str) -> Res {
    let q = text.to_owned();
    let hits = engine.query(move |s| s.search(&q, 30)).await.map_err(|e| e.to_string())?;
    let now = shhh_core::now_unix();
    for h in hits {
        let who = if h.from_me { "You".into() } else { h.sender_name };
        println!(
            "{:<8} {:<16} {} — {who}: {}\n         {}",
            relative_label(h.sent_at, now),
            h.channel.short_name(),
            h.thread_title,
            one_line(&h.snippet, 90),
            h.thread.as_str()
        );
    }
    Ok(())
}

/// The first AI account added, for `ask`.
async fn any_ai(engine: &EngineHandle) -> Result<Provider, String> {
    let list = engine.accounts().await.map_err(|e| e.to_string())?;
    list.iter()
        .filter(|a| a.channel == Channel::Ai)
        .find_map(|a| Provider::from_key(a.id.who()))
        .ok_or_else(|| "Add an AI first: shhh-cli add claude".into())
}

async fn ask(engine: &EngineHandle, question: &str) -> Res {
    let provider = any_ai(engine).await?;
    let client = shhh_ai::client_for(engine, provider).await.map_err(|e| e.to_string())?;
    let answer = shhh_ai::layer::ask_inbox(&client, engine, question).await.map_err(|e| e.to_string())?;
    println!("{}", answer.text);
    Ok(())
}

async fn chat(engine: &EngineHandle, rest: &[&str]) -> Res {
    let provider = rest
        .first()
        .and_then(|p| Provider::from_key(p))
        .ok_or("chat <claude|openai|gemini> <text>")?;
    let account = AccountId::new(Channel::Ai, provider.key());
    let thread = engine
        .start_thread(&account, ThreadKind::AiChat, shhh_ai::NEW_CHAT_TITLE)
        .await
        .map_err(|e| e.to_string())?;
    let sent = engine.send(&thread, &rest[1..].join(" "), None).await.map_err(|e| e.to_string())?;
    wait_sent(engine, sent).await?;
    for _ in 0..240 {
        let t = thread.clone();
        let reply = engine
            .query(move |s| s.messages(&t, None, 10).ok().and_then(|m| m.into_iter().rev().find(|m| !m.from_me)))
            .await;
        if let Some(r) = reply {
            println!("{}: {}\n\n(thread {})", r.sender_name, r.text, thread.as_str());
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Err("No reply after two minutes.".into())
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
}
