//! With the window's backend running, `shhh-cli mcp` relays to it over the data folder's
//! socket instead of starting a second engine: an account added through MCP shows up in the
//! window. Runs offline on the sandbox network.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use shhh_app::live::{Bridge, Update};

fn wait(b: &Bridge, secs: u64, mut done: impl FnMut(&Update) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        for u in b.drain() {
            if done(&u) {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn cli_mcp_drives_the_running_app() {
    let dir = std::env::temp_dir().join(format!("shhh-mcp-sock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // SAFETY: set before any other thread of this test binary reads the environment.
    unsafe { std::env::set_var("SHHH_DATA_DIR", &dir) };

    let b = Bridge::start();
    assert!(wait(&b, 20, |u| matches!(u, Update::Data { .. })), "the window's engine is up");
    let sock = dir.join("mcp.sock");
    let until = Instant::now() + Duration::from_secs(10);
    while !sock.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(sock.exists(), "the app serves MCP on its socket");

    let mut cli = Command::new(env!("CARGO_BIN_EXE_shhh-cli"))
        .arg("mcp")
        .env("SHHH_DATA_DIR", &dir)
        .env("SHHH_NO_AUTO_UPDATE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start shhh-cli");
    let mut stdin = cli.stdin.take().unwrap();
    let mut out = BufReader::new(cli.stdout.take().unwrap());
    let mut ask = |line: &str| {
        writeln!(stdin, "{line}").unwrap();
        let mut resp = String::new();
        out.read_line(&mut resp).unwrap();
        resp
    };

    let init = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#);
    assert!(init.contains("the running Shhh app"), "relayed to the app: {init}");
    let added = ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sign_in_start","arguments":{"network":"sandbox"}}}"#);
    let v: serde_json::Value = serde_json::from_str(&added).unwrap();
    let text: serde_json::Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let flow = text["flow"].as_str().expect("a flow id");
    let mut next = String::new();
    for id in 3..8 {
        next = ask(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"sign_in_next","arguments":{{"flow":"{flow}"}}}}}}"#
        ));
        if next.contains(r#"\"step\": \"done\""#) || next.contains("failed") {
            break;
        }
    }
    assert!(next.contains("done"), "sandbox sign-in finishes: {next}");
    assert!(
        wait(&b, 20, |u| matches!(u, Update::Data { accounts, .. } if !accounts.is_empty())),
        "the account added over MCP shows in the window"
    );

    drop(stdin);
    let until = Instant::now() + Duration::from_secs(10);
    while cli.try_wait().unwrap().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(cli.try_wait().unwrap().is_some(), "shhh-cli exits when the agent hangs up");
    let _ = std::fs::remove_dir_all(&dir);
}
