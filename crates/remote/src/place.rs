//! How a folder of a server is named in a program made for local paths.
//!
//! It is `/dev/null/<server>/<path there>`. `/dev/null` is no folder and only the
//! administrator could change that, so a call meant for local files fails on such a path
//! whatever it is: nothing can mistake the server's `/etc` for the one of this computer.
use crate::Address;
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

const BASE: &str = "/dev/null";

/// The path here for a path on a server. `.` and `..` are resolved, never above its root.
pub fn at(server: &Address, path: &Path) -> PathBuf {
    let mut p = Path::new(BASE).join(server.part());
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
    let server = Address::from_part(parts.next()?.as_os_str().to_str()?)?;
    Some((server, Path::new("/").join(parts.as_path())))
}

/// For people: `ssh://server/path`, the same with `davs://`, or the local path as it is.
pub fn shown(p: &Path) -> String {
    match split(p) {
        Some((server, path)) if server.is_web() => {
            let path = path.to_string_lossy();
            // These would mean something else when typed again.
            let path = path.replace('%', "%25");
            let path = path.replace('?', "%3F").replace('#', "%23");
            format!("{server}{path}")
        }
        Some((server, path)) => format!("ssh://{server}{}", path.display()),
        None => p.to_string_lossy().into_owned(),
    }
}

/// The name of a folder: that of its server if it is the first one there.
pub fn name(p: &Path) -> String {
    match split(p) {
        Some((server, path)) if path.parent().is_none() => server.short(),
        _ => p
            .file_name()
            .unwrap_or(p.as_os_str())
            .to_string_lossy()
            .into_owned(),
    }
}

/// Reads `ssh://server/path` or `davs://server/path` as typed. `None` if it is something else.
pub fn typed(text: &str) -> Option<PathBuf> {
    if let Some(a) = Address::parse(text).ok().filter(Address::is_web) {
        // Nothing in it says where the folder that is offered ends. A server that is connected
        // tells.
        let open = crate::sftp::all_open().into_iter();
        let found = open.filter_map(|s| Some((a.below(&s)?, s)));
        let nearest = found.min_by_key(|(rest, _)| rest.len());
        return Some(match nearest {
            Some((rest, server)) => at(&server, Path::new(OsStr::from_bytes(&rest))),
            None => at(&a, Path::new("/")),
        });
    }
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
    let cloud = Address::parse("davs://me@h/dav/me").unwrap();
    let p2 = at(&cloud, Path::new("/a b/100%?"));
    assert_eq!(split(&p2), Some((cloud.clone(), "/a b/100%?".into())));
    assert_eq!(shown(&p2), "davs://me@h/dav/me/a b/100%25%3F");
    assert_eq!((&*name(&p2), &*name(&root)), ("100%?", "me@web:22"));
    let top = at(&cloud, Path::new("/"));
    assert_eq!((&*name(&top), above(&top)), ("me@h", None));
    assert_eq!(typed("davs://me@h/dav/me/"), Some(top));
    // The system itself refuses.
    let e = std::fs::create_dir_all(&p).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotADirectory);
}
