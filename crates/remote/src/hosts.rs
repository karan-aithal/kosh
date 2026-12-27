//! Which servers there are, and what `ssh` would do to reach one. Also the addresses of those that
//! are reached with WebDAV.
//!
//! The list is made by reading only the names in the settings files. `ssh -G` gives the values,
//! but it also runs the commands of `Match exec` lines, so it is asked about one server at a
//! time, when the user opens it.
use std::{
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// What stands for a server on the command line of `ssh`: an alias, or a name or number with
/// a user and a port if they were given. Can only be made through [`Address::parse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    /// `[user@]host`. With WebDAV the user is written as in the address of a web page.
    to: String,
    port: Option<u16>,
    web: Option<Web>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Web {
    tls: bool,
    /// The folder that is offered, as it stands in the address: empty, or `/a/b%20c`.
    base: String,
}

const SCHEMES: [(&str, bool); 4] = [
    ("davs://", true),
    ("https://", true),
    ("dav://", false),
    ("http://", false),
];

/// `[user@]host[:port]`, taken apart.
type Parts<'a> = (Option<&'a str>, &'a str, Option<u16>);

fn parts(t: &str) -> Result<Parts<'_>, &'static str> {
    let (user, rest) = match t.rsplit_once('@') {
        Some((u, r)) => (Some(u), r),
        None => (None, t),
    };
    let (host, port) = match rest.strip_prefix('[').map(|r| r.split_once(']')) {
        Some(Some((h, ""))) => (h, None),
        Some(Some((h, p))) => (h, Some(p.strip_prefix(':').ok_or("Write [address]:port")?)),
        Some(None) => return Err("The ] is missing"),
        // With more than one colon it is an IPv6 number.
        None => match rest.split_once(':') {
            Some((h, p)) if !p.contains(':') => (h, Some(p)),
            _ => (rest, None),
        },
    };
    let port = match port.map(str::parse::<u16>) {
        None => None,
        Some(Ok(p)) if p > 0 => Some(p),
        _ => return Err("The port is a number from 1 to 65535"),
    };
    if host.is_empty() || user == Some("") {
        return Err("Type a server, for example me@example.org");
    }
    Ok((user, host, port))
}

/// Bytes as they stand in the address of a web page. `/` stays.
pub(crate) fn escape(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len());
    for &b in bytes {
        match b.is_ascii_alphanumeric() || b"-._~/@".contains(&b) {
            true => s.push(b.into()),
            false => s += &format!("%{b:02X}"),
        }
    }
    s
}

/// Back from `escape`. A `%` that means nothing stays as it is.
pub(crate) fn unescape(text: &str) -> Vec<u8> {
    let (mut out, mut rest) = (vec![], text.as_bytes());
    while let [b, after @ ..] = rest {
        let digit = |i: usize| (*after.get(i)? as char).to_digit(16);
        let code = digit(0).zip(digit(1)).filter(|_| *b == b'%');
        out.push(code.map_or(*b, |(h, l)| (h * 16 + l) as u8));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    out
}

impl Address {
    /// Reads `[ssh://][user@]host[:port]`. The error is a text for the user.
    pub fn parse(text: &str) -> Result<Address, &'static str> {
        let t = text.trim();
        for (scheme, tls) in SCHEMES {
            let start = t.get(..scheme.len());
            if start.is_some_and(|s| s.eq_ignore_ascii_case(scheme)) {
                return Address::parse_web(tls, &t[scheme.len()..]);
            }
        }
        let t = t.strip_prefix("ssh://").unwrap_or(t);
        let t = t.strip_suffix('/').unwrap_or(t);
        let (user, host, port) = parts(t)?;
        if [Some(host), user].into_iter().flatten().any(unsafe_name) {
            return Err("That can't be the name of a server");
        }
        let to = user.map_or(host.into(), |u| format!("{u}@{host}"));
        Ok(Address {
            to,
            port,
            web: None,
        })
    }

    fn parse_web(tls: bool, rest: &str) -> Result<Address, &'static str> {
        if rest.contains(['?', '#']) {
            return Err("Leave out the ? or # and what comes after it");
        }
        let (server, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, host, port) = parts(server)?;
        let user = user.map(unescape);
        if user.as_ref().is_some_and(|u| u.contains(&b':')) {
            return Err("Leave out the password. It is asked for when connecting");
        }
        let good = |b: u8| b.is_ascii_alphanumeric() || b"-.:_".contains(&b);
        if host.starts_with('-') || !host.bytes().all(good) {
            return Err("That can't be the name of a server");
        }
        let mut base = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let name = unescape(part);
            if matches!(&name[..], b"." | b"..") || name.iter().any(|b| matches!(b, 0 | b'/')) {
                return Err("That can't be the address of a folder");
            }
            base += &format!("/{}", escape(&name));
        }
        // Said or not, it is the same server.
        let port = port.filter(|p| *p != if tls { 443 } else { 80 });
        let host = host.to_ascii_lowercase();
        let to = user.map_or(host.clone(), |u| format!("{}@{host}", escape(&u)));
        let web = Some(Web { tls, base });
        Ok(Address { to, port, web })
    }

    /// Reached with WebDAV, not with `ssh`.
    pub fn is_web(&self) -> bool {
        self.web.is_some()
    }

    /// Everyone on the way can read what is sent.
    pub fn is_plain(&self) -> bool {
        self.web.as_ref().is_some_and(|w| !w.tls)
    }

    /// For WebDAV: whether it is encrypted, the host, the port and the folder that is offered.
    pub(crate) fn web(&self) -> Option<(bool, &str, u16, &str)> {
        let w = self.web.as_ref()?;
        let port = self.port.unwrap_or(if w.tls { 443 } else { 80 });
        Some((w.tls, self.names().1, port, &w.base))
    }

    /// The user as they are called, and the host.
    pub(crate) fn names(&self) -> (Option<String>, &str) {
        let (user, host) = match self.to.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, &*self.to),
        };
        let user = user.map(|u| match self.web {
            Some(_) => String::from_utf8_lossy(&unescape(u)).into_owned(),
            None => u.into(),
        });
        (user, host)
    }

    /// Without the folder that is offered, which can be long.
    pub fn short(&self) -> String {
        match self.web {
            Some(_) => self.to.clone(),
            None => self.to_string(),
        }
    }

    /// The path in `inner` that this address leads to, if it is the same server for the same user.
    pub(crate) fn below(&self, inner: &Address) -> Option<Vec<u8>> {
        let (a, b) = (self.web.as_ref()?, inner.web.as_ref()?);
        let rest = a.base.strip_prefix(&*b.base)?;
        let same = (&self.to, self.port, a.tls) == (&inner.to, inner.port, b.tls);
        (same && (rest.is_empty() || rest.starts_with('/'))).then(|| unescape(rest))
    }

    /// One part of a path that stands for this server. `ssh` never gets a name with a brace.
    pub(crate) fn part(&self) -> String {
        let all = self.to_string();
        match all.split_once("://").filter(|_| self.is_web()) {
            Some((scheme, rest)) => {
                let rest = rest.replace('%', "%25").replace('/', "%2F");
                format!("{{{scheme}}}{rest}")
            }
            None => all,
        }
    }

    /// Back from `part`.
    pub(crate) fn from_part(text: &str) -> Option<Address> {
        let Some((scheme, rest)) = text.strip_prefix('{').and_then(|t| t.split_once('}')) else {
            return Address::shown(text);
        };
        let rest = rest.replace("%2F", "/").replace("%25", "%");
        Address::parse(&format!("{scheme}://{rest}")).ok()
    }

    /// Back from the text of `Display`, for `ssh`. An alias may look like no address at all.
    pub(crate) fn shown(text: &str) -> Option<Address> {
        let alias = || (!text.is_empty() && !unsafe_name(text)).then(|| text.into());
        let alias = || {
            alias().map(|to| Address {
                to,
                port: None,
                web: None,
            })
        };
        Address::parse(text)
            .ok()
            .filter(|a| !a.is_web())
            .or_else(alias)
    }

    /// The end of a command line for `ssh`.
    pub(crate) fn args(&self) -> Vec<String> {
        let port = self.port.map(|p| ["-p".into(), p.to_string()]);
        let mut all: Vec<String> = port.into_iter().flatten().collect();
        all.extend(["--".into(), self.to.clone()]);
        all
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (user, host) = match self.to.rsplit_once('@') {
            Some((u, h)) => (format!("{u}@"), h),
            None => (String::new(), &*self.to),
        };
        if let Some(w) = &self.web {
            f.write_str(if w.tls { "davs://" } else { "dav://" })?;
        }
        match self.port {
            None if host.contains(':') && self.is_web() => write!(f, "{user}[{host}]"),
            None => write!(f, "{}", self.to),
            Some(p) if host.contains(':') => write!(f, "{user}[{host}]:{p}"),
            Some(p) => write!(f, "{user}{host}:{p}"),
        }?;
        f.write_str(self.web.as_ref().map_or("", |w| &w.base))
    }
}

/// Could be taken for an option, or do harm where the user's own settings put the name into a
/// command (`ProxyCommand ... %h`). Newer versions of `ssh` refuse the same characters.
fn unsafe_name(n: &str) -> bool {
    n.starts_with('-')
        // It is also a part of a path, see `place`.
        || matches!(n, "." | "..")
        || n.contains('/')
        || n.chars()
            .any(|c| c.is_control() || c.is_whitespace() || "'`\"$\\;&<>|(){}\u{fffd}".contains(c))
}

/// The settings of the user, where `ssh` looks for them.
pub fn user_config() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    home.join(".ssh/config")
}

/// The names in the user's settings and those of the system, in their order.
pub fn from_config() -> Vec<Address> {
    let mut names = vec![];
    for f in [user_config(), "/etc/ssh/ssh_config".into()] {
        let dir = f.parent().unwrap_or(Path::new("/")).to_owned();
        read(&f, &dir, 0, &mut names);
    }
    names
}

/// The words of a line, taken apart as `ssh` does it.
fn words(line: &str) -> Vec<String> {
    let mut all = vec![];
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if matches!(chars.peek(), None | Some('#')) {
            return all;
        }
        let (mut word, mut quote) = (String::new(), None);
        while let Some(c) = chars.next_if(|c| quote.is_some() || !c.is_whitespace()) {
            match c {
                '\\' => word.push(chars.next_if(|c| "'\"\\ ".contains(*c)).unwrap_or(c)),
                _ if quote == Some(c) => quote = None,
                '"' | '\'' if quote.is_none() => quote = Some(c),
                _ => word.push(c),
            }
        }
        all.push(word);
    }
}

/// Files that cannot be read are passed over: `ssh` itself complains when a server is opened.
fn read(file: &Path, dir: &Path, depth: u8, names: &mut Vec<Address>) {
    // Not from a pipe, which could wait for ever.
    if depth > 16 || !file.is_file() {
        return;
    }
    let mut text = vec![];
    let opened = std::fs::File::open(file);
    if opened
        .and_then(|f| f.take(4 << 20).read_to_end(&mut text))
        .is_err()
    {
        return;
    }
    for line in String::from_utf8_lossy(&text).lines() {
        let line = line.trim();
        let Some(end) = line.find(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let (key, rest) = line.split_at(end);
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest);
        if key.eq_ignore_ascii_case("host") {
            for w in words(rest) {
                // Patterns are not servers.
                if w.contains(['*', '?', '!']) || unsafe_name(&w) || w.is_empty() {
                    continue;
                }
                // Not through `parse`: in an alias, `:` and `[` mean nothing.
                let a = Address {
                    to: w,
                    port: None,
                    web: None,
                };
                if !names.contains(&a) {
                    names.push(a);
                }
            }
        } else if key.eq_ignore_ascii_case("include") {
            for w in words(rest) {
                let path = match (w.strip_prefix("~/"), std::env::home_dir()) {
                    (Some(r), Some(home)) => home.join(r),
                    _ => dir.join(w),
                };
                for f in matching(&path) {
                    read(&f, dir, depth + 1, names);
                }
            }
        }
    }
}

/// The files a path with wildcards stands for, sorted.
fn matching(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?', '[']) {
            found.iter_mut().for_each(|f| f.push(part));
            continue;
        }
        let Ok(g) = globset::Glob::new(&name).map(|g| g.compile_matcher()) else {
            return vec![];
        };
        let inside = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten();
        let fits = |n: &std::ffi::OsStr| {
            g.is_match(n) && (name.starts_with('.') || !n.to_string_lossy().starts_with('.'))
        };
        let next = found.into_iter().flat_map(inside);
        let next = next.filter(|e| fits(&e.file_name())).map(|e| e.path());
        found = next.collect();
        found.sort();
    }
    found
}

/// What `ssh` would use for one server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub host: String,
    pub port: String,
    pub user: String,
    /// Servers it goes through on the way, separated by commas.
    pub jump: Option<String>,
    /// A command of the user that makes the connection.
    pub command: Option<String>,
    pub keys: Vec<String>,
    /// Unknown servers are refused without a question.
    pub strict: bool,
}

/// Asks `ssh`. May take up to ten seconds, and runs the user's `Match exec` commands.
/// `config` is read in place of the usual files.
pub fn settings(a: &Address, config: Option<&Path>) -> io::Result<Settings> {
    if let Some((tls, host, port, _)) = a.web() {
        return Ok(Settings {
            // So that an answer kept for one way is never used for the other.
            host: format!("{}://{host}", if tls { "davs" } else { "dav" }),
            port: port.to_string(),
            user: a.names().0.unwrap_or_default(),
            ..Settings::default()
        });
    }
    // `timeout` also ends what `ssh` started.
    let mut c = Command::new("timeout");
    c.args(["-k", "2", "10", "ssh"]);
    if let Some(f) = config {
        c.arg("-F").arg(f);
    }
    c.arg("-G").args(a.args());
    let out = c.env("LC_ALL", "C").stdin(Stdio::null()).output()?;
    if out.status.code() == Some(124) {
        return Err(io::Error::other("a command in them didn't finish"));
    }
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        // The first line names the file and the line in it.
        let line = said.lines().find(|l| !l.starts_with("Pseudo-terminal"));
        let line = line.unwrap_or("ssh gave no reason");
        return Err(io::Error::other(line.trim().to_owned()));
    }
    let mut s = Settings::default();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some((key, v)) = line.split_once(' ') else {
            continue;
        };
        let v = v.to_owned();
        match key {
            "hostname" => s.host = v,
            "port" => s.port = v,
            "user" => s.user = v,
            "proxyjump" if v != "none" => s.jump = Some(v),
            "proxycommand" if v != "none" => s.command = Some(v),
            "stricthostkeychecking" => s.strict = v == "true" || v == "yes",
            "identityfile" => s.keys.push(v),
            _ => {}
        }
    }
    Ok(s)
}

#[test]
fn addresses() {
    for (text, to, port, shown) in [
        ("web", "web", None, "web"),
        (" me@example.org ", "me@example.org", None, "me@example.org"),
        ("me@h:2222", "me@h", Some(2222), "me@h:2222"),
        ("ssh://me@h:22/", "me@h", Some(22), "me@h:22"),
        ("a@corp@h", "a@corp@h", None, "a@corp@h"),
        ("::1", "::1", None, "::1"),
        (
            "me@[fe80::1%eth0]:7",
            "me@fe80::1%eth0",
            Some(7),
            "me@[fe80::1%eth0]:7",
        ),
        ("[::1]", "::1", None, "::1"),
    ] {
        let a = Address::parse(text).unwrap();
        assert_eq!((a.to.as_str(), a.port), (to, port), "{text}");
        assert_eq!(a.to_string(), shown);
        assert_eq!(Address::parse(shown).unwrap(), a);
    }
    for bad in [
        "",
        " ",
        "@h",
        "me@",
        ":22",
        "h:0",
        "h:65536",
        "h:x",
        "h:",
        "[::1",
        "[::1]x",
        "[]:3",
        "-oProxyCommand=touch /tmp/x",
        "-oProxyCommand=x",
        "me@-x",
        "-l@h",
        "a b",
        "a\nb",
        "h;x",
        "$(x)@h",
        "h`x`",
        "h|x",
        "a\0b",
        "h\u{1b}[1m",
    ] {
        assert!(Address::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn addresses_of_the_web() {
    for (text, shown) in [
        ("davs://me@h", "davs://me@h"),
        ("HTTPS://me@H:443/", "davs://me@h"),
        ("http://h:80/dav//x/", "dav://h/dav/x"),
        ("dav://h:443", "dav://h:443"),
        ("https://a@b.org@h:5006/x", "davs://a@b.org@h:5006/x"),
        ("davs://J%20D@h/f/J D/100%", "davs://J%20D@h/f/J%20D/100%25"),
        ("davs://h/%c3%a4", "davs://h/%C3%A4"),
        ("davs://h/ä", "davs://h/%C3%A4"),
        ("davs://me@[::1]/x", "davs://me@[::1]/x"),
        ("davs://[::1]:7", "davs://[::1]:7"),
    ] {
        let a = Address::parse(text).unwrap();
        assert_eq!(a.to_string(), shown, "{text}");
        assert_eq!(Address::parse(shown).as_ref(), Ok(&a));
        let part = a.part();
        assert!(!part.contains('/') && unsafe_name(&part), "{part}");
        assert_eq!(Address::from_part(&part), Some(a));
        assert_eq!(Address::shown(shown), None, "never for ssh");
    }
    for bad in [
        "davs://",
        "davs:///x",
        "davs://me:secret@h",
        "davs://me%3Asecret@h",
        "davs://h/a/../b",
        "davs://h/%2e%2E",
        "davs://h/a%2Fb",
        "davs://h/a%00",
        "davs://h/a?b",
        "davs://h/a#b",
        "davs://-h",
        "davs://h\r\nX: y/",
        "davs://a b/",
        "davs://h:0",
    ] {
        assert!(Address::parse(bad).is_err(), "{bad:?}");
    }
    let of = |t: &str| Address::parse(t).unwrap();
    let below = |a: &str, b: &str| of(a).below(&of(b));
    assert_eq!(
        below("davs://h/a/b%20c", "davs://h/a"),
        Some(b"/b c".to_vec())
    );
    assert_eq!(below("davs://h/ab", "davs://h/a"), None);
    assert_eq!(below("davs://me@h/a", "davs://h/a"), None);
    assert_eq!(below("dav://h/a", "davs://h/a"), None);
    assert_eq!(settings(&of("davs://J%20D@h/x"), None).unwrap().user, "J D");
}

#[test]
fn names_and_values_are_those_of_ssh() {
    use std::fs;
    let d = std::env::temp_dir().join(format!("fm-hosts-{}", std::process::id()));
    fs::create_dir_all(d.join("more.d")).unwrap();
    let main = d.join("config");
    fs::write(
        &main,
        format!(
            "# Host no\nInclude more.d/*.conf {}/config\nHost web \"quoted\" *.lan !not a#b # note\n \
             HostName web.example.org\n\tUser me\nHOST=eq\n Port 2200\nHost web -bad 'x;y'\n\
             Match host mat\n Port 7\nHost *\n User other\n",
            d.display()
        ),
    )
    .unwrap();
    // One that includes itself, one hidden, one that `*.conf` does not mean.
    fs::write(
        d.join("more.d/2.conf"),
        "Host two\n ProxyJump web\nInclude more.d/2.conf\n",
    )
    .unwrap();
    fs::write(d.join("more.d/1.conf"), "Host one\n IdentityFile ~/k\n").unwrap();
    fs::write(d.join("more.d/.3.conf"), "Host hidden\n").unwrap();
    fs::write(d.join("more.d/4.txt"), "Host four\n").unwrap();
    let mut names = vec![];
    read(&main, &d, 0, &mut names);
    let names: Vec<String> = names.iter().map(ToString::to_string).collect();
    assert_eq!(names, ["one", "two", "web", "quoted", "a#b", "eq"]);

    // `ssh` looks for relative names in ~/.ssh, and refuses files that include themselves.
    fs::write(d.join("more.d/2.conf"), "Host two\n ProxyJump web\n").unwrap();
    let text = fs::read_to_string(&main).unwrap();
    let text = text.replace(&format!(" {}/config", d.display()), "");
    fs::write(
        &main,
        text.replace("more.d", &format!("{}/more.d", d.display())),
    )
    .unwrap();
    let ask = |a: &str| settings(&Address::parse(a).unwrap(), Some(&main)).unwrap();
    let web = ask("web");
    assert_eq!(
        (&*web.host, &*web.user, &*web.port),
        ("web.example.org", "me", "22")
    );
    assert_eq!(ask("a#b").host, "web.example.org");
    assert_eq!((&*ask("eq").port, &*ask("eq").user), ("2200", "other"));
    assert_eq!(ask("eq:99").port, "99");
    assert_eq!(ask("mat").port, "7");
    assert_eq!(ask("two").jump.as_deref(), Some("web"));
    assert_eq!(ask("one").keys, ["~/k"]);
    assert_eq!(ask("x@[::1]").host, "::1");
    assert_eq!(ask("x@[::1]").user, "x");

    fs::write(&main, "Host web\nFoo bar\n").unwrap();
    let e = settings(&Address::parse("web").unwrap(), Some(&main)).unwrap_err();
    assert!(e.to_string().contains("line 2"), "{e}");
    fs::remove_dir_all(d).unwrap();
}
