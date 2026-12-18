//! The app's side of the sign-in window, against a stand-in `shhh-web` that answers jobs the
//! way the real one does.

use shhh_app::web_window::WebWindow;
use shhh_core::login::CookieWanted;

#[tokio::test]
async fn cookies_then_a_page_check_then_close() {
    let dir = std::env::temp_dir().join(format!("shhh-web-fake-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = dir.join("shhh-web");
    std::fs::write(
        &fake,
        r#"#!/bin/sh
read job; echo 'not json'; echo '{"cookies":{"SID":"s1","OSID":"o1"}}'
read job; echo '{"values":{"botguard_token":"{\"token\":\"t\"}"}}'
read job; echo '{"error":"closed"}'
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    unsafe { std::env::set_var("SHHH_WEB_BIN", &fake) };

    let want = vec![CookieWanted { name: "SID".into(), domain: ".google.com".into(), required: true }];
    let mut w = WebWindow::open().unwrap();
    let c = w.ask("Sign in", "https://accounts.google.com", &want, None, false).await.unwrap();
    assert_eq!(c["SID"], "s1");
    assert_eq!(c["OSID"], "o1");
    let v = w.ask("Sign in", "https://messages.google.com/web/config", &[], Some("1"), false).await.unwrap();
    assert_eq!(v["botguard_token"], r#"{"token":"t"}"#);
    let e = w.ask("Sign in", "https://x", &want, None, false).await.unwrap_err();
    assert_eq!(e, "You closed the sign-in window.");
    let e = w.ask("Sign in", "https://x", &want, None, false).await.unwrap_err();
    assert!(e.contains("quit") || e.contains("closed"), "{e}");
}
