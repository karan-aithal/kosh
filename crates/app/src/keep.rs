//! Answers for `ssh` in the system's keyring, for those the user ticked "Remember". They are
//! kept nowhere else: without a keyring the question comes each time.
use gtk::{gio, glib, prelude::*};
use libsecret::{prelude::*, Item, Schema, SchemaAttributeType, SchemaFlags, SearchFlags};
use remote::{Address, Question, Settings};
use std::{collections::HashMap, time::Duration};
use zeroize::Zeroizing;

/// Which answer. Shown in the system's program for passwords by its label.
#[derive(Clone, Debug, PartialEq)]
pub struct What {
    label: String,
    kind: &'static str,
    of: String,
}

pub enum Found {
    Text(Zeroizing<String>),
    /// Or it is locked, and stays so.
    Nothing,
    NoKeyring,
}

fn password(s: &Settings) -> What {
    let who = format!("{}@{}", s.user, s.host);
    What {
        label: format!("Password of {who}, port {} (file manager)", s.port),
        kind: "password",
        // With the port: behind it can be another computer.
        of: format!("{who}:{}", s.port),
    }
}

fn passphrase(key: &str) -> What {
    What {
        label: format!("Passphrase of {key} (file manager)"),
        kind: "passphrase",
        of: key.into(),
    }
}

/// Of an encrypted backup.
pub fn backup(dir: &std::path::Path) -> What {
    let of = dir.to_string_lossy().into_owned();
    What {
        label: format!("Password of the backup {of} (file manager)"),
        kind: "backup",
        of,
    }
}

/// Of the program with larger language models that listens there.
pub fn local(at: std::net::SocketAddr) -> What {
    let name = classify::local::name(at);
    What {
        label: format!("Key of {name} at {at} (file manager)"),
        kind: "local",
        of: at.to_string(),
    }
}

/// Whatever could be kept for this server.
pub fn all(s: &Settings) -> Vec<What> {
    let home = glib::home_dir();
    let full = |k: &String| match k.strip_prefix("~/") {
        Some(k) => home.join(k).to_string_lossy().into_owned(),
        None => k.clone(),
    };
    let keys = s.keys.iter().map(|k| passphrase(&full(k)));
    [password(s)].into_iter().chain(keys).collect()
}

/// Only for the questions of `ssh` itself, never for one that a server has written. A password
/// has to be for the server that was asked for, not for one on the way there.
pub async fn what(server: &Address, q: &Question) -> Option<What> {
    match q {
        Question::Passphrase(key) => Some(passphrase(key)),
        Question::Password(who) => {
            let (server, web) = (server.clone(), server.is_web());
            let s = gio::spawn_blocking(move || remote::settings(&server, None)).await;
            let s = s.ok()?.ok()?;
            // With WebDAV nothing lies on the way that could ask.
            let own = web || *who == format!("{}@{}", s.user, s.host);
            own.then(|| password(&s))
        }
        _ => None,
    }
}

fn schema() -> Schema {
    let text = SchemaAttributeType::String;
    let names = HashMap::from([("kind", text), ("of", text)]);
    Schema::new("kosh.Answer", SchemaFlags::NONE, names)
}

impl What {
    fn about(&self) -> HashMap<&str, &str> {
        HashMap::from([("kind", self.kind), ("of", &self.of)])
    }

    async fn search(&self, how: SearchFlags) -> Result<Option<Item>, glib::Error> {
        let found = libsecret::password_search_future(Some(&schema()), self.about(), how).await?;
        Ok(found.into_iter().find_map(|i| i.downcast::<Item>().ok()))
    }

    /// With `ask` the system may ask the user to unlock the keyring.
    pub async fn find(&self, ask: bool) -> Found {
        // A keyring that hangs must not keep the question from the user.
        let soon = Duration::from_secs(5);
        let first = glib::future_with_timeout(soon, self.search(SearchFlags::LOAD_SECRETS));
        let mut item = match first.await {
            Ok(Ok(i)) => i,
            _ => return Found::NoKeyring,
        };
        if ask && item.as_ref().is_some_and(|i| i.is_locked()) {
            let how = SearchFlags::UNLOCK | SearchFlags::LOAD_SECRETS;
            item = self.search(how).await.unwrap_or(None);
        }
        let text = item.and_then(|i| String::from_utf8(i.secret()?.get()).ok());
        text.map_or(Found::Nothing, |t| Found::Text(Zeroizing::new(t)))
    }

    pub async fn is_kept(&self) -> bool {
        matches!(self.search(SearchFlags::NONE).await, Ok(Some(_)))
    }

    /// In the place of an older one.
    pub async fn keep(&self, text: &str) -> Result<(), glib::Error> {
        let schema = schema();
        libsecret::password_store_future(Some(&schema), self.about(), None, &self.label, text).await
    }

    pub async fn forget(&self) -> Result<(), glib::Error> {
        match libsecret::password_clear_future(Some(&schema()), self.about()).await {
            // It says so if there was nothing.
            Err(_) if !self.is_kept().await => Ok(()),
            r => r,
        }
    }
}

/// Needs a keyring of its own, so it runs only where that was made: see `ci.yml`. Never set
/// `FM_TEST_KEYRING` where the keyring is that of a person.
#[test]
fn kept_and_forgotten() {
    if std::env::var_os("FM_TEST_KEYRING").is_none() {
        return println!("keyring: not tested, no FM_TEST_KEYRING");
    }
    let main = glib::MainContext::new();
    let _own = main.acquire().unwrap();
    let run = main.with_thread_default(|| {
        main.block_on(async {
            let text = |f| match f {
                Found::Text(t) => Some(t.to_string()),
                Found::Nothing => None,
                Found::NoKeyring => panic!("no keyring"),
            };
            let s = |port: &str| Settings {
                host: "h".into(),
                port: port.into(),
                user: "me".into(),
                jump: None,
                command: None,
                keys: vec!["/k y".into()],
                strict: false,
            };
            let (a, b) = (password(&s("22")), password(&s("2222")));
            assert_eq!(text(a.find(false).await), None);
            a.keep("öld \"$x").await.unwrap();
            a.keep("new").await.unwrap();
            assert_eq!(text(a.find(false).await).as_deref(), Some("new"));
            assert_eq!(text(b.find(false).await), None, "another port");
            let key = passphrase("/k y");
            key.keep("").await.unwrap();
            assert_eq!(text(key.find(true).await).as_deref(), Some(""));
            assert_eq!(all(&s("22")), [a.clone(), key.clone()]);
            for w in all(&s("22")) {
                assert!(w.is_kept().await);
                w.forget().await.unwrap();
                assert!(!w.is_kept().await);
                w.forget().await.unwrap();
            }
            // One that is written by a server, whatever it says.
            let server = Address::parse("me@h").unwrap();
            let q = Question::Server {
                who: "me@h".into(),
                text: "me@h's password: ".into(),
            };
            assert_eq!(what(&server, &q).await, None);
            let q = |who: &str| Question::Password(who.into());
            assert_eq!(what(&server, &q("me@h")).await, Some(a));
            assert_eq!(what(&server, &q("me@gate")).await, None);
        })
    });
    run.unwrap();
}
