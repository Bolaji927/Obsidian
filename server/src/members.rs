//! Accounts for co-workers. The admin (the server's first login) invites people by link; each
//! account has its own data file, login and two-step sign-in, app tokens, share links, reminders
//! and backups, in `<data folder>/accounts/<id>/`. The admin's own files stay where they were.
//! `members.json`, next to the admin's data file, lists the accounts, their pending invite (its
//! hash), and whether they're turned off. Everything lives under one folder, so the server can move
//! to another machine by copying it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::Workspace;
use crate::accounts::{equal, hex, now, random_bytes, sha256, write_private};

/// An invite link works this long.
pub const INVITE_DAYS: i64 = 7;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Member {
    pub id: String,
    /// Who the admin invited ("Sam"), shown in the admin's list until they pick a user name.
    pub label: String,
    pub created: i64,
    /// When they first signed in through their invite.
    #[serde(default)]
    pub joined: Option<i64>,
    /// The hash of the invite link's secret, while one is open.
    #[serde(default)]
    pub invite: Option<String>,
    #[serde(default)]
    pub invite_expires: i64,
    /// Turned off: no sign-in, no tokens, no reminders; the data is kept.
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    members: Vec<Member>,
}

pub struct Members {
    path: PathBuf,
    folder: PathBuf,
    pub list: Mutex<Vec<Member>>,
    /// The workspaces opened so far, by id.
    open: Mutex<HashMap<String, Arc<Workspace>>>,
}

/// What an invite link is, checked: for a new account or a password reset.
pub struct Invite {
    pub member: Member,
    /// The user name, when the link resets a password.
    pub name: Option<String>,
}

impl Members {
    /// `folder` is the data folder, the one holding the admin's data file.
    pub fn open(folder: &Path) -> Members {
        let path = folder.join("members.json");
        let file: File =
            std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Members { path, folder: folder.to_path_buf(), list: Mutex::new(file.members), open: Mutex::new(HashMap::new()) }
    }

    fn save(&self, list: &[Member]) {
        if let Ok(text) = serde_json::to_string_pretty(&File { members: list.to_vec() }) {
            write_private(&self.path, &text);
        }
    }

    pub fn folder_of(&self, id: &str) -> PathBuf {
        self.folder.join("accounts").join(id)
    }

    pub fn get(&self, id: &str) -> Option<Member> {
        self.list.lock().unwrap().iter().find(|m| m.id == id).cloned()
    }

    /// The workspace of an account that has joined, opening it the first time.
    pub fn workspace(&self, id: &str) -> Option<Arc<Workspace>> {
        let member = self.get(id)?;
        member.joined?;
        self.load(&member.id).ok()
    }

    fn load(&self, id: &str) -> Result<Arc<Workspace>, String> {
        if let Some(open) = self.open.lock().unwrap().get(id) {
            return Ok(open.clone());
        }
        let folder = self.folder_of(id);
        std::fs::create_dir_all(&folder).map_err(|e| format!("Can't make {}: {e}", folder.display()))?;
        let workspace = Workspace::open(id, &folder.join("OpenBoard.sqlite"))?;
        Ok(self.open.lock().unwrap().entry(id.to_string()).or_insert(workspace).clone())
    }

    /// Every account that has joined and isn't turned off.
    pub fn active(&self) -> Vec<Arc<Workspace>> {
        let ids: Vec<String> = self
            .list
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.joined.is_some() && !m.disabled)
            .map(|m| m.id.clone())
            .collect();
        ids.iter().filter_map(|id| self.load(id).ok()).collect()
    }

    /// A new account, waiting for its person: returns it and the invite's secret (`<id>.<secret>`).
    pub fn invite(&self, label: &str) -> (Member, String) {
        let id = hex(&random_bytes::<5>());
        let secret = hex(&random_bytes::<24>());
        let member = Member {
            id: id.clone(),
            label: label.to_string(),
            created: now(),
            joined: None,
            invite: Some(sha256(&secret)),
            invite_expires: now() + INVITE_DAYS * 86_400,
            disabled: false,
        };
        let mut list = self.list.lock().unwrap();
        list.push(member.clone());
        self.save(&list);
        (member, format!("{id}.{secret}"))
    }

    /// A fresh link for an account: to join, or, once joined, to set a new password.
    pub fn reinvite(&self, id: &str) -> Option<String> {
        let secret = hex(&random_bytes::<24>());
        let mut list = self.list.lock().unwrap();
        let member = list.iter_mut().find(|m| m.id == id)?;
        member.invite = Some(sha256(&secret));
        member.invite_expires = now() + INVITE_DAYS * 86_400;
        let link = format!("{}.{secret}", member.id);
        self.save(&list);
        Some(link)
    }

    pub fn set_disabled(&self, id: &str, disabled: bool) -> bool {
        let mut list = self.list.lock().unwrap();
        let Some(member) = list.iter_mut().find(|m| m.id == id) else { return false };
        member.disabled = disabled;
        self.save(&list);
        true
    }

    pub fn set_label(&self, id: &str, label: &str) -> bool {
        let mut list = self.list.lock().unwrap();
        let Some(member) = list.iter_mut().find(|m| m.id == id) else { return false };
        member.label = label.to_string();
        self.save(&list);
        true
    }

    /// The account an invite link opens, if the link is good.
    pub fn check(&self, link: &str) -> Option<Invite> {
        let (id, secret) = link.trim().split_once('.')?;
        let member = self.get(id)?;
        let hash = member.invite.as_deref()?;
        if member.disabled || member.invite_expires < now() || !equal(hash, &sha256(secret)) {
            return None;
        }
        let name = member.joined.and_then(|_| self.workspace(id)).and_then(|w| w.accounts.name());
        Some(Invite { member, name })
    }

    /// Uses an invite: the account's workspace, its invite closed and the account marked joined.
    pub fn accept(&self, link: &str) -> Result<Arc<Workspace>, String> {
        let invite = self.check(link).ok_or("This invite link has expired or was replaced. Ask for a new one.")?;
        let workspace = self.load(&invite.member.id)?;
        let mut list = self.list.lock().unwrap();
        if let Some(member) = list.iter_mut().find(|m| m.id == invite.member.id) {
            member.invite = None;
            member.joined.get_or_insert(now());
        }
        self.save(&list);
        Ok(workspace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_open_an_account_once_and_can_be_replaced() {
        let dir = std::env::temp_dir().join(format!("openboard-members-{}", hex(&random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        let members = Members::open(&dir);
        let (sam, link) = members.invite("Sam");
        assert!(members.workspace(&sam.id).is_none(), "no workspace until they join");
        assert!(members.check(&format!("{link}x")).is_none());
        assert!(members.check(&link).unwrap().name.is_none());
        let workspace = members.accept(&link).unwrap();
        assert!(dir.join("accounts").join(&sam.id).join("OpenBoard.sqlite").exists());
        assert!(members.check(&link).is_none(), "a link works once");
        assert!(Arc::ptr_eq(&workspace, &members.workspace(&sam.id).unwrap()));
        assert_eq!(members.active().len(), 1);

        let reset = members.reinvite(&sam.id).unwrap();
        assert!(members.check(&reset).is_some());
        members.set_disabled(&sam.id, true);
        assert!(members.check(&reset).is_none(), "a turned-off account's links don't work");
        assert!(members.active().is_empty());

        let reopened = Members::open(&dir);
        assert!(reopened.get(&sam.id).unwrap().disabled);
        assert!(reopened.get(&sam.id).unwrap().joined.is_some());
        let text = std::fs::read_to_string(dir.join("members.json")).unwrap();
        assert!(!text.contains(reset.split_once('.').unwrap().1), "only the invite's hash is kept");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
