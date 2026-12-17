//! The keeper end to end on a real socket: hello, and cookies read from a Firefox profile.
#![cfg(unix)]

use shhh_auth::client::{Client, Cookies};
use shhh_auth::proto::Wanted;

#[test]
fn answers_over_its_socket() {
    let home = tempfile::tempdir().unwrap();
    let profiles = if cfg!(target_os = "macos") {
        home.path().join("Library/Application Support/Firefox/Profiles/x.default")
    } else {
        home.path().join(".mozilla/firefox/x.default")
    };
    std::fs::create_dir_all(&profiles).unwrap();
    let db = rusqlite::Connection::open(profiles.join("cookies.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE moz_cookies (host TEXT, name TEXT, value TEXT, expiry INTEGER);
         INSERT INTO moz_cookies VALUES ('.google.com', '__Secure-1PSID', 'psid', 4000000000);",
    )
    .unwrap();
    drop(db);
    // SAFETY: this test binary runs this one test.
    unsafe { std::env::set_var("HOME", home.path()) };

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("auth.sock");
    let s = socket.clone();
    std::thread::spawn(move || shhh_auth::server::serve(&s));
    let client = (0..100)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            Client::existing(socket.clone())
        })
        .expect("keeper listening");
    assert_eq!(client.hello().unwrap(), shhh_auth::PROTOCOL_VERSION);

    let want = |name: &str, required| Wanted { name: name.into(), domain: ".google.com".into(), required };
    match client.cookies(&[want("__Secure-1PSID", true), want("__Secure-1PSIDTS", false)]).unwrap() {
        Cookies::Found { browser, cookies, .. } => {
            assert_eq!(browser, "Firefox");
            assert_eq!(cookies.0["__Secure-1PSID"], "psid");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(client.cookies(&[want("SID", true)]).unwrap(), Cookies::Missing { .. }));
}
