//! How a folder of a server is named in a program made for local paths.
//!
//! It is `/dev/null/<server>/<path there>`. `/dev/null` is no folder and only the
//! administrator could change that, so a call meant for local files fails on such a path
//! whatever it is: nothing can mistake the server's `/etc` for the one of this computer.
use crate::Address;
use std::path::{Component, Path, PathBuf};

const BASE: &str = "/dev/null";

/// The path here for a path on a server. `.` and `..` are resolved, never above its root.
pub fn at(server: &Address, path: &Path) -> PathBuf {
    let mut p = Path::new(BASE).join(server.to_string());
    let mut deep = 0;
    for c in path.components() {
        match c {
            Component::Normal(n) => {
                p.push(n);
                deep += 1;
            }
            Component::ParentDir if deep > 0 => {
                p.pop();
                deep -= 1;
            }
            _ => {}
        }
    }
    p
}

/// The server and the path there. `None` for everything on this computer.
pub fn split(p: &Path) -> Option<(Address, PathBuf)> {
    let rest = p.strip_prefix(BASE).ok()?;
    let mut parts = rest.components();
    let server = Address::shown(parts.next()?.as_os_str().to_str()?)?;
    Some((server, Path::new("/").join(parts.as_path())))
}

/// For people: `ssh://server/path`, or the local path as it is.
pub fn shown(p: &Path) -> String {
    match split(p) {
        Some((server, path)) => format!("ssh://{server}{}", path.display()),
        None => p.to_string_lossy().into_owned(),
    }
}

/// Reads `ssh://server/path` as typed. `None` if it is something else.
pub fn typed(text: &str) -> Option<PathBuf> {
    let rest = text.trim_start().strip_prefix("ssh://")?;
    let (server, path) = rest.split_once('/').unwrap_or((rest, ""));
    on(server, Path::new(path))
}

/// The path here for a path on the server with this name. `None` if it can't be a name.
pub fn on(server: &str, path: &Path) -> Option<PathBuf> {
    Some(at(&Address::shown(server)?, path))
}

/// The folder above. A server ends at its own root.
pub fn above(p: &Path) -> Option<&Path> {
    let up = p.parent()?;
    (up != Path::new(BASE)).then_some(up)
}

#[test]
fn places() {
    let web = Address::parse("me@web:22").unwrap();
    let p = at(&web, Path::new("/var/www"));
    assert_eq!(p, Path::new("/dev/null/me@web:22/var/www"));
    assert_eq!(split(&p), Some((web.clone(), "/var/www".into())));
    assert_eq!(shown(&p), "ssh://me@web:22/var/www");
    assert_eq!(typed("ssh://me@web:22/var/www/"), Some(p.clone()));
    let root = at(&web, Path::new("/"));
    assert_eq!(split(&root), Some((web.clone(), "/".into())));
    assert_eq!(shown(&root), "ssh://me@web:22/");
    assert_eq!((above(&p), above(&root)), (p.parent(), None));
    for out in ["/../../etc", "../..", "a/../../../etc/../etc"] {
        let p = at(&web, Path::new(out));
        assert!(p == root || p == root.join("etc"), "{p:?}");
    }
    for local in ["/", "/dev", "/dev/null", "/etc", "web/x", "/dev/nullx/web"] {
        assert_eq!(split(Path::new(local)), None, "{local}");
    }
    assert_eq!(above(Path::new("/etc")), Some(Path::new("/")));
    for bad in [
        "ssh://",
        "ssh:///etc",
        "ssh://-x/etc",
        "ssh://../etc",
        "/etc",
        "ssh://./etc",
    ] {
        assert_eq!(typed(bad), None, "{bad}");
    }
    // The system itself refuses.
    let e = std::fs::create_dir_all(&p).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotADirectory);
}
