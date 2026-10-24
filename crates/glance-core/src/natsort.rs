//! Natural ("human") ordering: `img2 < img10`, case-insensitive.
//!
//! [`natural_cmp`] compares two strings directly; [`natural_key`] turns a string into bytes
//! whose plain byte order is the same, for sorting many names (the key is built once per
//! name instead of re-parsing both names in every comparison).

use std::cmp::Ordering;

/// Compares two strings naturally: runs of digits compare by numeric value,
/// everything else compares case-insensitively. Ties fall back to the raw strings, so the
/// order is total.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ra, mut rb) = (a, b);
    loop {
        let (Some(ca), Some(cb)) = (ra.chars().next(), rb.chars().next()) else {
            return match (ra.is_empty(), rb.is_empty()) {
                (true, true) => a.cmp(b),
                (true, false) => Ordering::Less,
                _ => Ordering::Greater,
            };
        };
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let (na, rest_a) = split_digits(ra);
            let (nb, rest_b) = split_digits(rb);
            let ord = cmp_numeric(na, nb);
            if ord != Ordering::Equal {
                return ord;
            }
            (ra, rb) = (rest_a, rest_b);
        } else {
            let ord = ca.to_lowercase().cmp(cb.to_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            (ra, rb) = (&ra[ca.len_utf8()..], &rb[cb.len_utf8()..]);
        }
    }
}

/// Splits off the leading run of ASCII digits.
fn split_digits(s: &str) -> (&str, &str) {
    let end = s.bytes().position(|b| !b.is_ascii_digit()).unwrap_or(s.len());
    s.split_at(end)
}

fn cmp_numeric(a: &str, b: &str) -> Ordering {
    let ta = a.trim_start_matches('0');
    let tb = b.trim_start_matches('0');
    ta.len()
        .cmp(&tb.len())
        .then_with(|| ta.cmp(tb))
        // "01" after "1" so the order is total and stable.
        .then_with(|| a.len().cmp(&b.len()))
}

/// A sort key: `natural_key(a).cmp(&natural_key(b)) == natural_cmp(a, b)` except for the
/// final raw-string tie-break (equal keys; compare the strings themselves for that).
///
/// Encoding: other characters as lowercase UTF-8 (UTF-8 byte order is code point order);
/// a digit run as the byte `'0'` (where digits sit among the characters, so a number sorts
/// against letters the way its first digit would), then the significant length and the
/// original length as big-endian `u32`, then the significant digits.
pub fn natural_key(s: &str) -> Box<[u8]> {
    let mut out = Vec::with_capacity(s.len() + 8);
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c.is_ascii_digit() {
            let (digits, tail) = split_digits(rest);
            let significant = digits.trim_start_matches('0');
            out.push(b'0');
            out.extend_from_slice(&(significant.len() as u32).to_be_bytes());
            out.extend_from_slice(significant.as_bytes());
            out.extend_from_slice(&(digits.len() as u32).to_be_bytes());
            rest = tail;
        } else {
            let mut buf = [0u8; 4];
            for l in c.to_lowercase() {
                out.extend_from_slice(l.encode_utf8(&mut buf).as_bytes());
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out.into_boxed_slice()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_compare_by_value() {
        let mut v = vec!["img10.jpg", "img2.jpg", "IMG1.jpg", "img02.jpg", "a.jpg", "img100.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            vec!["a.jpg", "IMG1.jpg", "img2.jpg", "img02.jpg", "img10.jpg", "img100.jpg"]
        );
    }

    #[test]
    fn handles_cyrillic_and_case() {
        assert_eq!(natural_cmp("Фото 2", "фото 10"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ABD"), Ordering::Less);
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
        assert_eq!(natural_cmp("x", "x1"), Ordering::Less);
    }

    #[test]
    fn huge_numbers_do_not_overflow() {
        assert_eq!(
            natural_cmp("a99999999999999999999999", "a100000000000000000000000"),
            Ordering::Less
        );
    }

    /// The key orders exactly like the comparison (up to its raw tie-break).
    #[test]
    fn key_matches_comparison() {
        // Deterministic pseudo-random names from a small alphabet that hits every case:
        // digits with leading zeros, case, punctuation around digits, Cyrillic, ß (two
        // lowercase forms are irrelevant: its lowercase is itself) and İ (lowercases to two
        // characters).
        const ALPHABET: [&str; 16] = [
            "0", "1", "2", "9", "a", "B", "z", "_", "-", " ", ".", "Я", "ж", "İ", "00", "10",
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let names: Vec<String> = (0..3000)
            .map(|_| {
                let len = 1 + next() % 6;
                (0..len).map(|_| ALPHABET[(next() % 16) as usize]).collect()
            })
            .collect();
        for pair in names.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let by_cmp = natural_cmp(a, b);
            let by_key = natural_key(a).cmp(&natural_key(b)).then_with(|| a.cmp(b));
            assert_eq!(by_cmp, by_key, "{a:?} vs {b:?}");
        }
        let mut x = names.clone();
        let mut y = names;
        x.sort_by(|a, b| natural_cmp(a, b));
        y.sort_by_cached_key(|s| (natural_key(s), s.clone()));
        assert_eq!(x, y);
    }
}
