//! What Gmail can do to a thread besides sending and reading it: unread, archive, star, trash,
//! spam and labels. Each is a label change on the whole thread (`threads.modify`), or the
//! thread's trash call; the next sync brings the store up to date.

use serde_json::json;
use shhh_core::{Action, ConnectorError};

use crate::GmailConnector;

impl GmailConnector {
    pub(crate) async fn act_on(&self, thread: &str, action: &Action) -> Result<(), ConnectorError> {
        let (add, remove): (Vec<String>, Vec<String>) = match action {
            Action::MarkUnread => (vec!["UNREAD".into()], vec![]),
            Action::Archive(true) => (vec![], vec!["INBOX".into()]),
            Action::Archive(false) => (vec!["INBOX".into()], vec![]),
            Action::Star(true) => (vec!["STARRED".into()], vec![]),
            Action::Star(false) => (vec![], vec!["STARRED".into()]),
            Action::Spam(true) => (vec!["SPAM".into()], vec!["INBOX".into()]),
            Action::Spam(false) => (vec!["INBOX".into()], vec!["SPAM".into()]),
            Action::Trash(on) => {
                let verb = if *on { "trash" } else { "untrash" };
                self.call(reqwest::Method::POST, &format!("/threads/{thread}/{verb}"), &[], None).await?;
                self.wake.notify_one();
                return Ok(());
            }
            Action::Labels { add, remove } => (self.label_ids(add, true).await?, self.label_ids(remove, false).await?),
            // Gmail has no reactions or edits; deleting for good is the trash's job.
            Action::React { .. } | Action::Unreact { .. } | Action::Edit { .. } | Action::Delete { .. } | Action::Mute(_) => {
                return Err(ConnectorError::Unsupported);
            }
        };
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        let body = json!({ "addLabelIds": add, "removeLabelIds": remove });
        self.call(reqwest::Method::POST, &format!("/threads/{thread}/modify"), &[], Some(body)).await?;
        self.wake.notify_one();
        Ok(())
    }

    /// Label ids for label names, matched without case (`Inbox`, `Starred` and the other
    /// system labels included). A name with no label is made when `create`, else an error
    /// that lists the labels there are.
    async fn label_ids(&self, names: &[String], create: bool) -> Result<Vec<String>, ConnectorError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let listed = self.get("/labels", &[]).await?;
        let labels: Vec<(&str, &str)> = listed["labels"]
            .as_array()
            .map(|a| a.iter().filter_map(|l| Some((l["id"].as_str()?, l["name"].as_str()?))).collect())
            .unwrap_or_default();
        let mut ids = Vec::with_capacity(names.len());
        for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
            if let Some((id, _)) = labels.iter().find(|(id, n)| n.eq_ignore_ascii_case(name) || id.eq_ignore_ascii_case(name)) {
                ids.push((*id).to_owned());
            } else if create {
                let made = self
                    .call(reqwest::Method::POST, "/labels", &[], Some(json!({ "name": name, "labelListVisibility": "labelShow", "messageListVisibility": "show" })))
                    .await?;
                ids.push(made["id"].as_str().unwrap_or_default().to_owned());
            } else {
                let known: Vec<&str> = labels.iter().map(|(_, n)| *n).collect();
                return Err(ConnectorError::Fatal(format!("No Gmail label called {name}. Labels: {}", known.join(", "))));
            }
        }
        Ok(ids)
    }
}
