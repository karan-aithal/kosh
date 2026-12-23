//! Natural name order: "file2" before "file10", ignoring case and accents.
//! Names that differ only in those ways are told apart by their bytes, so two
//! different names never compare equal and a name can be looked up.
use std::cmp::Ordering;

pub fn cmp(a: &[u8], b: &[u8]) -> Ordering {
    let main = if a.is_ascii() && b.is_ascii() {
        ascii(a, b)
    } else {
        key(a).cmp(&key(b))
    };
    main.then_with(|| a.cmp(b))
}

/// Length of the number at the start of `s`, and the number without leading zeros.
fn number(s: &[u8]) -> (usize, &[u8]) {
    let digits = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
    let n = digits(s);
    let zeros = s[..n].iter().take_while(|&&c| c == b'0').count();
    (n, &s[zeros..n])
}

/// The same order as comparing `key`s, without building them.
fn ascii(mut a: &[u8], mut b: &[u8]) -> Ordering {
    loop {
        let (Some(x), Some(y)) = (a.first(), b.first()) else {
            return a.len().cmp(&b.len());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let ((n, p), (m, q)) = (number(a), number(b));
            // Without leading zeros, the longer number is the bigger one.
            let o = p.len().cmp(&q.len()).then_with(|| p.cmp(q));
            if o.is_ne() {
                return o;
            }
            (a, b) = (&a[n..], &b[m..]);
        } else {
            let o = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
            if o.is_ne() {
                return o;
            }
            (a, b) = (&a[1..], &b[1..]);
        }
    }
}

/// Bytes that sort plainly in natural order: the folded name, with each number
/// written as `0`, its length, its digits.
pub fn key(name: &[u8]) -> Vec<u8> {
    let folded = crate::fold(name);
    let mut s = folded.as_bytes();
    let mut out = Vec::with_capacity(s.len() + 4);
    while let Some(&c) = s.first() {
        if c.is_ascii_digit() {
            let (n, digits) = number(s);
            // A Linux name has at most 255 bytes, so the length fits.
            out.extend([b'0', digits.len().min(255) as u8]);
            out.extend_from_slice(digits);
            s = &s[n..];
        } else {
            out.push(c);
            s = &s[1..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_order() {
        let want = [
            ".hidden",
            "2",
            "10",
            "a1b2",
            "a1b10",
            "Album",
            "ete",
            "Été",
            "file",
            "file1",
            "File2",
            "file02b",
            "file10",
            "file99999999999999999999998",
            "file99999999999999999999999",
            "file_a",
            "zoo",
            "日本",
        ];
        let mut got = want;
        got.reverse();
        got.sort_by(|a, b| cmp(a.as_bytes(), b.as_bytes()));
        assert_eq!(got, want);
    }

    /// The shortcut for plain names must agree with the keys, always.
    #[test]
    fn shortcut_agrees_with_keys_and_no_two_names_are_equal() {
        let mut x = 1u64;
        let mut name = || -> Vec<u8> {
            let mut next = |n: u64| {
                x = x
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (x >> 33) % n
            };
            (0..next(7))
                .map(|_| b"aAbB0019_. "[next(11) as usize])
                .collect()
        };
        for _ in 0..200_000 {
            let (a, b) = (name(), name());
            assert_eq!(ascii(&a, &b), key(&a).cmp(&key(&b)), "{a:?} {b:?}");
            assert_eq!(cmp(&a, &b).is_eq(), a == b);
        }
    }
}
