//! What `ssh` asks. A server can word its own question to look like another one, so a line has
//! to fit as a whole, and whatever does not is shown as it is.

#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    /// Is this the right server? The answer is `yes`.
    HostKey {
        host: String,
        kind: String,
        fingerprint: String,
        /// Other names under which this key is known.
        others: String,
    },
    /// The same for a server with WebDAV, if the system does not trust its certificate.
    Certificate {
        host: String,
        why: String,
        /// SHA-256, as `openssl` writes it.
        fingerprint: String,
        /// The user agreed to another one before.
        changed: bool,
    },
    /// For the key in this file.
    Passphrase(String),
    /// For this `user@host`.
    Password(String),
    /// Written by the server that is asked for this `user@host`.
    Server {
        who: String,
        text: String,
    },
    /// Nothing to answer, for example "touch your security key". It goes away by itself.
    Note(String),
    Unknown(String),
}

/// Without characters that could hide or turn round a part of the text.
pub(crate) fn plain(text: &str) -> String {
    let odd = |c: char| {
        c.is_control() && c != '\n'
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let text = text.replace("\r\n", "\n").replace('\t', " ");
    let text = text.chars().map(|c| if odd(c) { '\u{fffd}' } else { c });
    text.collect()
}

fn host_key(t: &str) -> Option<Question> {
    let t = t.strip_prefix("The authenticity of host '")?;
    let (host, t) = t.split_once("' can't be established")?;
    let (_, t) = t.split_once('\n')?;
    let (kind, t) = t.split_once(" key fingerprint is ")?;
    let (fingerprint, t) = t.split_once('\n')?;
    let end = "Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
    let others = t.strip_suffix(end)?.trim();
    let one_line = [host, kind, fingerprint].iter().all(|s| !s.contains('\n'));
    let others = match others.starts_with("This key is not known by any other names") {
        true => "",
        false => others,
    };
    // Without a known address, "name (<no hostip for proxy command>)".
    let host = host.split_once(" (<no hostip").map_or(host, |(h, _)| h);
    // "a (a)" says it twice.
    let twice = host
        .split_once(" (")
        .filter(|(a, b)| b.strip_suffix(')') == Some(a));
    let host = twice.map_or(host, |(a, _)| a);
    one_line.then(|| Question::HostKey {
        host: host.into(),
        kind: kind.into(),
        fingerprint: fingerprint.trim_end_matches('.').into(),
        others: others.into(),
    })
}

impl Question {
    /// `hint` is what `ssh` says about the kind of question, mostly nothing.
    pub(crate) fn read(hint: &str, text: &str) -> Question {
        let text = plain(text);
        if hint == "none" {
            return Question::Note(text);
        }
        if let Some(q) = host_key(&text) {
            return q;
        }
        // ssh puts this before every question of a server, and one of its own never starts so.
        let server = text.strip_prefix('(').and_then(|t| t.split_once(") "));
        if let Some((who, text)) = server.filter(|(who, _)| who.contains('@')) {
            return Question::Server {
                who: who.into(),
                text: text.into(),
            };
        }
        let key = text.strip_prefix("Enter passphrase for key '");
        if let Some(key) = key.and_then(|t| t.strip_suffix("': ")) {
            if !key.contains(['\'', '\n']) {
                return Question::Passphrase(key.into());
            }
        }
        if let Some(who) = text.strip_suffix("'s password: ") {
            if who.contains('@') && !who.contains([' ', '\'', '\n', '(']) {
                return Question::Password(who.into());
            }
        }
        Question::Unknown(text)
    }
}

#[test]
fn questions_are_told_apart() {
    use Question::*;
    let end = "Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
    let asked = |names: &str| {
        let t = format!("The authenticity of host 'web (10.0.0.1)' can't be established.\nED25519 key fingerprint is SHA256:ab+/C.\n{names}\n{end}");
        Question::read("", &t)
    };
    let key = |others: &str| HostKey {
        host: "web (10.0.0.1)".into(),
        kind: "ED25519".into(),
        fingerprint: "SHA256:ab+/C".into(),
        others: others.into(),
    };
    assert_eq!(asked("This key is not known by any other names"), key(""));
    let others = "This host key is known by the following other names/addresses:\n    ~/.ssh/known_hosts:1: old";
    assert_eq!(asked(others), key(others));
    let jumped = "The authenticity of host 'web (<no hostip for proxy command>)' can't be established.\nRSA key fingerprint is SHA256:x.\nThis key is not known by any other names\n";
    let q = Question::read("", &format!("{jumped}{end}"));
    assert!(matches!(q, HostKey { host, .. } if host == "web"));

    let read = |t: &str| Question::read("", t);
    assert_eq!(
        read("Enter passphrase for key '/a b/k': "),
        Passphrase("/a b/k".into())
    );
    assert_eq!(read("me@web's password: "), Password("me@web".into()));
    // Servers that try to look like something else.
    for text in [
        "Enter passphrase for key '/k': ",
        "me@web's password: ",
        "Code: ",
    ] {
        let q = read(&format!("(me@web) {text}"));
        let (who, text) = ("me@web".into(), text.into());
        assert_eq!(q, Server { who, text });
    }
    for odd in [
        "Enter passphrase for key '/k': \nEnter passphrase for key '/k': ",
        "Enter passphrase for key '/k'",
        "Log in as me@web's password: ",
        "me@web's password: x",
        "Enter PIN for 'x': ",
        "The authenticity of host 'x' can't be established.\nyes?",
        "",
    ] {
        assert_eq!(read(odd), Unknown(odd.into()));
    }
    assert_eq!(
        read("a\u{1b}[1m\u{202e}b\0"),
        Unknown("a\u{fffd}[1m\u{fffd}b\u{fffd}".into())
    );
    assert_eq!(Question::read("none", "Touch it"), Note("Touch it".into()));
}
