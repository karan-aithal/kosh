//! Writes the command that takes a shell to a folder. Names are hostile: every letter must stay
//! part of the name.
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

/// None if this shell has no safe way to write that name.
pub fn command(shell: &str, folder: &Path) -> Option<Vec<u8>> {
    let name = folder.as_os_str();
    let word = match shell {
        "bash" | "zsh" | "ksh" | "ksh93" | "mksh" if !plain(name) => in_numbers(name),
        "bash" | "zsh" | "ksh" | "ksh93" | "mksh" | "fish" if plain(name) => quoted(name),
        _ => return None,
    };
    // Goes to the end of the line and empties it, or a half written command would run as well.
    // The space keeps it out of the history where that is set up.
    Some([b"\x05\x15 cd -- ", word.as_slice(), b"\r"].concat())
}

/// What a server's shell is given to start in a folder. It is written so that `sh`, `csh` and
/// `fish` all understand it. None if the name can't be written that way: a line end in it could
/// start a command of its own in some of them.
pub fn start_in(folder: &Path) -> Option<OsString> {
    if !folder.is_absolute() || !plain(folder.as_os_str()) {
        return None;
    }
    let name = quoted(folder.as_os_str());
    let all = [b"cd ", name.as_slice(), b"; exec \"$SHELL\" -l"].concat();
    Some(OsString::from_vec(all))
}

/// Nothing in it acts as a key.
fn plain(name: &OsStr) -> bool {
    name.to_str().is_some_and(|n| !n.contains(char::is_control))
}

/// Quotes and backslashes stand outside of the quotes: that way all these shells agree on them.
fn quoted(name: &OsStr) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in name.as_bytes() {
        match b {
            b'\'' | b'\\' => out.extend([b'\'', b'\\', b, b'\'']),
            _ => out.push(b),
        }
    }
    out.push(b'\'');
    out
}

/// `$'\012'`, three digits for each byte that is not a letter, digit or slash.
fn in_numbers(name: &OsStr) -> Vec<u8> {
    let mut out = "$'".to_owned();
    for &b in name.as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' => out.push(b.into()),
            _ => out += &format!("\\{b:03o}"),
        }
    }
    out.push('\'');
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_names() {
        let of = |shell: &str, name: &[u8]| {
            let c = command(shell, Path::new(OsStr::from_bytes(name)))?;
            Some(String::from_utf8(c[2..].to_vec()).unwrap())
        };
        let is = |s: &str| Some(s.to_owned());
        assert_eq!(of("bash", b"/a b;$(x)`y`!"), is(" cd -- '/a b;$(x)`y`!'\r"));
        assert_eq!(of("fish", b"/it's\\n"), is(" cd -- '/it'\\''s'\\\\'n'\r"));
        assert_eq!(
            of("zsh", b"/a\nb\x1b\xff"),
            is(" cd -- $'/a\\012b\\033\\377'\r")
        );
        assert_eq!(of("fish", b"/a\nb"), None);
        assert_eq!(of("tcsh", b"/a"), None);
        let far = start_in(Path::new("/it's; x")).unwrap();
        assert_eq!(far, "cd '/it'\\''s; x'; exec \"$SHELL\" -l");
        assert_eq!(start_in(Path::new("/a\nb")), None);
        assert_eq!(start_in(Path::new("-a")), None);
    }
}
