//! What streamer mode keeps off the screen: the stretches of a text that say who the user is or let
//! someone in. [`hidden`] finds them; the text engine ([`crate::text::TextLayout`], which lays out every
//! word the app shows) draws [`DOTS`] dots in the place of each while the mode is on, so no surface has to
//! remember to. Only what is drawn changes: the text itself, what is copied and what agents read stay.
//!
//! Found are email addresses, keys and tokens by the shape their makers give them, values given to a name
//! like `API_KEY` or `password`, private keys, a sign-in written into an address, the user's name in the path
//! of a home folder, and public IP addresses. A plain name, a street or a picture is not: nothing in a text
//! says that it is private.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;

/// How many dots stand for something hidden, however long it is: its length would say something too.
pub const DOTS: usize = 6;

/// What keys and tokens of well-known services begin with. What follows must be long and hold a digit.
const PREFIXES: [&str; 31] = [
    "sk-",
    "sk_",
    "rk_live_",
    "rk_test_",
    "pk_live_",
    "whsec_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xapp-",
    "xai-",
    "gsk_",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "npm_",
    "pypi-",
    "hf_",
    "dop_v1_",
    "shpat_",
    "SG.",
    "eyJ",
    "AGE-SECRET-KEY-",
];
/// Shortest rest of a key after its prefix.
const KEY_REST: usize = 16;
/// The same where the text ends in it: a reply still being written must not show the first half of one.
const KEY_BEGUN: usize = 6;
/// Shortest run of nothing but Base64 that is taken for a key's line.
const BLOB: usize = 60;
/// How far a name or an address is followed: longer is neither, and hostile text costs no more.
const REACH: usize = 64;
/// The same for a key or a value.
const LONGEST: usize = 4096;

/// The stretches of `text` to hide, in order and apart. `own` is the user's name on this computer, which is
/// recognised in more places than another's.
#[must_use]
pub fn hidden(text: &str, own: Option<&str>) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let bytes = text.as_bytes();
    let own = own.filter(|name| !name.is_empty());
    let mut at = 0;
    while at < bytes.len() {
        let starts = at == 0 || !is_word(bytes[at - 1]);
        let hit = match bytes[at] {
            b'@' => email(bytes, at, own),
            b'.' => ipv4(text, at),
            b':' => sign_in(bytes, at).or_else(|| ipv6(text, at)).or_else(|| assigned(bytes, at)),
            b'=' => assigned(bytes, at),
            b'-' if bytes[at..].starts_with(b"-----BEGIN ") => private_key(text, at),
            b'U' | b'u' | b'h' | b'H' if starts => home(bytes, at, own),
            _ => None,
        };
        let hit = hit.or_else(|| if starts { key(bytes, at).or_else(|| blob(bytes, at)) } else { None });
        match hit {
            Some(range) => {
                at = range.end.max(at + 1);
                found.push(range);
            }
            None => at += 1,
        }
    }
    // An address is found from its middle, so it may reach back over what was found before it.
    found.sort_by_key(|range| range.start);
    found.dedup_by(|next, kept| {
        let meets = next.start <= kept.end;
        if meets {
            kept.end = kept.end.max(next.end);
        }
        meets
    });
    found
}

/// Whether `byte` is part of a word: no key or folder name starts right after one.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn is_separator(byte: u8) -> bool {
    matches!(byte, b'/' | b'\\')
}

/// How many bytes from `from` on are `wanted`, as far as [`LONGEST`].
fn run(bytes: &[u8], from: usize, wanted: impl Fn(u8) -> bool) -> usize {
    bytes[from..].iter().take(LONGEST).take_while(|byte| wanted(**byte)).count()
}

/// How many bytes before `to` are `wanted`, at most [`REACH`] of them.
fn run_back(bytes: &[u8], to: usize, wanted: impl Fn(u8) -> bool) -> usize {
    bytes[..to].iter().rev().take(REACH).take_while(|byte| wanted(**byte)).count()
}

/// `bytes` to [`REACH`] after `at`: all an IP address can take.
fn near(bytes: &[u8], at: usize) -> &[u8] {
    &bytes[..bytes.len().min(at + REACH)]
}

/// The email address around the `@` at `at`; or the user at a computer, as a shell's prompt says it.
fn email(bytes: &[u8], at: usize, own: Option<&str>) -> Option<Range<usize>> {
    let local = run_back(bytes, at, |b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-'));
    let start = at - local;
    let name = &bytes[start..at];
    // Nobody's own: how git names its user, and senders no one reads.
    if name.is_empty() || [&b"git"[..], b"noreply", b"no-reply"].iter().any(|no| name.eq_ignore_ascii_case(no)) {
        return None;
    }
    let mut end = at + 1 + run(bytes, at + 1, |b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    while end > at + 1 && !bytes[end - 1].is_ascii_alphanumeric() {
        end -= 1;
    }
    let host = &bytes[at + 1..end];
    if host.is_empty() {
        return None;
    }
    if own.is_some_and(|own| name.eq_ignore_ascii_case(own.as_bytes())) {
        return Some(start..end);
    }
    if let Some(dot) = host.iter().rposition(|b| *b == b'.') {
        let last = &host[dot + 1..];
        // `icon@2x.png` is a picture at twice its size.
        let picture = [&b"png"[..], b"jpg", b"jpeg", b"gif", b"webp", b"svg", b"avif"]
            .iter()
            .any(|kind| last.eq_ignore_ascii_case(kind));
        (dot > 0 && last.len() >= 2 && last.iter().all(u8::is_ascii_alphabetic) && !picture).then_some(start..end)
    } else {
        // Still being written: hidden before its last part comes. A package at a version is not one.
        let version = [&b"latest"[..], b"next", b"beta", b"canary", b"main", b"master"].contains(&host);
        (end == bytes.len() && host[0].is_ascii_alphabetic() && !version && !host[1..].iter().any(u8::is_ascii_digit))
            .then_some(start..end)
    }
}

/// The user's name in the path of a home folder, whose `Users` or `home` is at `at`.
fn home(bytes: &[u8], at: usize, own: Option<&str>) -> Option<Range<usize>> {
    let rest = &bytes[at..];
    let is = |word: &[u8]| rest.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word));
    let word = if is(b"users") {
        5
    } else if is(b"home") {
        4
    } else {
        return None;
    };
    let gap = run(bytes, at + word, is_separator);
    // Claude Code and others name a folder after a path, with dashes for what separates it.
    let dashed = gap == 0 && bytes.get(at + word) == Some(&b'-');
    let start = at + word + if dashed { 1 } else { gap };
    if start == at + word {
        return None;
    }
    if let Some(own) = own
        && let Some(named) = bytes.get(start..start + own.len())
        && named.eq_ignore_ascii_case(own.as_bytes())
        && !bytes.get(start + own.len()).copied().is_some_and(is_word)
    {
        return Some(start..start + own.len());
    }
    if dashed || !is_root(bytes, at, word == 4) {
        return None;
    }
    let mut end = start + run(bytes, start, |b| is_word(b) || matches!(b, b'.' | b'-'));
    while end > start && bytes[end - 1] == b'.' {
        end -= 1;
    }
    let name = &bytes[start..end];
    let nobody = [&b"public"[..], b"shared", b"default", b"runner", b"user", b"username", b"you", b"me", b"name"];
    (!name.is_empty() && !nobody.iter().any(|no| name.eq_ignore_ascii_case(no))).then_some(start..end)
}

/// Whether the folder at `at` stands where a disk keeps its home folders: `/home`, `/Users`, `C:\Users`,
/// `/c/Users`; and not somewhere in a project or a web address.
fn is_root(bytes: &[u8], at: usize, unix: bool) -> bool {
    if !(if unix { &b"home"[..] } else { b"Users" }).iter().eq(&bytes[at..at + if unix { 4 } else { 5 }]) {
        return false;
    }
    let before = at - run_back(bytes, at, is_separator);
    if before == at {
        return false;
    }
    let parent = run_back(bytes, before, |b| is_word(b) || matches!(b, b':' | b'.' | b'-' | b'~' | b'$' | b'}' | b'>'));
    let parent = &bytes[before - parent..before];
    match parent {
        [] => true,
        _ if unix => parent.ends_with(b":"),
        [drive] | [drive, b':'] => drive.is_ascii_alphabetic(),
        _ => parent.eq_ignore_ascii_case(b"file:"),
    }
}

/// A key or token that starts at `at`, known by its prefix; or what follows `Bearer`.
fn key(bytes: &[u8], at: usize) -> Option<Range<usize>> {
    let rest = &bytes[at..];
    let in_key = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    let (start, body) = if rest.get(..7).is_some_and(|word| word.eq_ignore_ascii_case(b"bearer ")) {
        (at + 7, at + 7)
    } else {
        let prefix = PREFIXES.iter().find(|prefix| rest.starts_with(prefix.as_bytes()))?;
        (at, at + prefix.len())
    };
    let mut end = body + run(bytes, body, in_key);
    while end > body && bytes[end - 1] == b'.' {
        end -= 1;
    }
    let least = if end == bytes.len() { KEY_BEGUN } else { KEY_REST };
    (end - body >= least && bytes[body..end].iter().any(u8::is_ascii_digit)).then_some(start..end)
}

/// A long run of Base64 at `at`: a line of a private key that stands by itself, as in a diff.
fn blob(bytes: &[u8], at: usize) -> Option<Range<usize>> {
    let in_blob = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    // The sign of a diff's line is none of it. Any other is read once, from its start: the parts of a long
    // path are no starts of their own.
    let signs = |at: usize| bytes[at] == b'+' && (at == 0 || bytes[at - 1] == b'\n');
    if signs(at) || (at > 0 && in_blob(&bytes[at - 1]) && !signs(at - 1)) {
        return None;
    }
    let long = bytes[at..].iter().take_while(|b| in_blob(b)).count();
    let held = &bytes[at..at + long];
    let has = |kind: fn(&u8) -> bool| held.iter().any(kind);
    (long >= BLOB && has(u8::is_ascii_digit) && has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase))
        .then(|| at..at + long)
}

/// The private key whose first line starts at `at`, to its last line or the text's end.
fn private_key(text: &str, at: usize) -> Option<Range<usize>> {
    const LAST: &str = "PRIVATE KEY-----";
    let bytes = text.as_bytes();
    let kind = at + 11;
    // `RSA `, `OPENSSH ` or nothing stands before it.
    let body = kind + run(bytes, kind, |b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ').min(REACH);
    if !bytes[kind..body].ends_with(b"PRIVATE KEY") {
        return None;
    }
    let end = text[body..].find(LAST).map_or(text.len(), |last| body + last + LAST.len());
    Some(at..end)
}

/// The user and password in an address, whose `://` starts at `at`.
fn sign_in(bytes: &[u8], at: usize) -> Option<Range<usize>> {
    if !bytes[at..].starts_with(b"://") {
        return None;
    }
    let start = at + 3;
    let long = bytes[start..]
        .iter()
        .take(4 * REACH)
        .take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'@' | b'"' | b'\'' | b'`' | b'<' | b'>'))
        .count();
    let held = &bytes[start..start + long];
    (bytes.get(start + long) == Some(&b'@') && held.contains(&b':')).then(|| start..start + long)
}

/// The value given, by the `=` or `:` at `at`, to a name that says it is a secret.
fn assigned(bytes: &[u8], at: usize) -> Option<Range<usize>> {
    let blank = |b: u8| b == b' ';
    let mut to = at - run_back(bytes, at, blank);
    let quoted_name = to > 0 && matches!(bytes[to - 1], b'"' | b'\'');
    to -= usize::from(quoted_name);
    let name = &bytes[to - run_back(bytes, to, |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))..to];
    let ends = |words: &[&str]| {
        words.iter().any(|word| {
            name.len() >= word.len() && name[name.len() - word.len()..].eq_ignore_ascii_case(word.as_bytes())
        })
    };
    // `API_KEY=…` as an environment writes it, and `"password": "…"` as a settings file does.
    let shouted = !name.iter().any(u8::is_ascii_lowercase)
        && ends(&["KEY", "SECRET", "TOKEN", "PASSWORD", "PASSWD", "PASSPHRASE", "PASS", "PWD", "CREDENTIALS"]);
    let told = ends(&[
        "password",
        "passwd",
        "passphrase",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "access_token",
        "accesstoken",
        "refresh_token",
        "refreshtoken",
        "auth_token",
        "authtoken",
        "secret_key",
        "secretkey",
        "private_key",
    ]);
    if !shouted && !told {
        return None;
    }
    let space = run(bytes, at + 1, blank);
    let start = at + 1 + space;
    let (start, end) = match *bytes.get(start)? {
        quote @ (b'"' | b'\'') => {
            let start = start + 1;
            (start, start + run(bytes, start, |b| b != quote && b != b'\n'))
        }
        // Without quotes only an environment's `NAME=value`, not a line of code.
        _ if shouted && bytes[at] == b'=' && space == 0 && !blank(bytes[at.saturating_sub(1)]) => {
            (start, start + run(bytes, start, |b| !b.is_ascii_whitespace() && !matches!(b, b';' | b'"' | b'\'' | b'`')))
        }
        _ => return None,
    };
    let value = &bytes[start..end];
    // A name for the value, or a call that gets it, is not the value.
    let stands_for = matches!(value.first(), Some(b'$' | b'%' | b'{' | b'<' | b'(' | b'[' | b'&' | b'=' | b'>'));
    (value.len() >= 6 && !stands_for && !value.contains(&b'(')).then_some(start..end)
}

/// The public IPv4 address whose first dot is at `at`.
fn ipv4(text: &str, at: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let start = at - run_back(bytes, at, |b| b.is_ascii_digit());
    let end = at + run(near(bytes, at), at, |b| b.is_ascii_digit() || b == b'.');
    let end = end - run_back(&bytes[..end], end, |b| b == b'.');
    let apart = start == 0 || !(is_word(bytes[start - 1]) || matches!(bytes[start - 1], b'.' | b'-'));
    if start == at || !apart || bytes.get(end).copied().is_some_and(|b| is_word(b) || b == b'-') {
        return None;
    }
    let address: Ipv4Addr = text.get(start..end)?.parse().ok()?;
    let [first, second, ..] = address.octets();
    let inside = address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation()
        || (first == 100 && (64..128).contains(&second))
        || first == 0
        || first >= 224;
    (!inside).then_some(start..end)
}

/// The public IPv6 address whose first colon is at `at`.
fn ipv6(text: &str, at: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let start = at - run_back(bytes, at, |b| b.is_ascii_hexdigit());
    let end = at + run(near(bytes, at), at, |b| b.is_ascii_hexdigit() || b == b':');
    if start == at || (start > 0 && is_word(bytes[start - 1])) || bytes.get(end).copied().is_some_and(is_word) {
        return None;
    }
    let address: Ipv6Addr = text.get(start..end)?.trim_end_matches(':').parse().ok()?;
    let segments = address.segments();
    // What the internet routes, without the part kept for examples.
    (segments[0] & 0xe000 == 0x2000 && segments[..2] != [0x2001, 0x0db8]).then_some(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` with what is hidden of it as `•`.
    fn seen(text: &str) -> String {
        let mut shown = String::new();
        let mut at = 0;
        for range in hidden(text, Some("jerry")) {
            shown.push_str(&text[at..range.start]);
            shown.push('•');
            at = range.end;
        }
        shown + &text[at..]
    }

    #[test]
    fn addresses_of_people_are_hidden() {
        for (text, shown) in [
            ("Signed in as me@example.com · Max", "Signed in as • · Max"),
            ("mailto:a.b+c@mail.example.co.uk.", "mailto:•."),
            ("Ada <ada@example.com>, bob@example.org", "Ada <•>, •"),
            ("writing to ada@exam", "writing to •"),
            ("jerry@DESKTOP-7 ~ $ ls", "• ~ $ ls"),
        ] {
            assert_eq!(seen(text), shown);
        }
        for left in [
            "git@github.com:acme/app.git",
            "noreply@anthropic.com",
            "npm i pnpm@latest",
            "react@18.2.0 and @types/node",
            "icon@2x.png",
            "@app.route and a @ b",
            "a@",
        ] {
            assert_eq!(seen(left), left);
        }
    }

    #[test]
    fn the_name_in_a_home_folder_is_hidden() {
        for (text, shown) in [
            (r"C:\Users\jerry\.atroxabot", r"C:\Users\•\.atroxabot"),
            (r#""C:\\Users\\jerry\\x""#, r#""C:\\Users\\•\\x""#),
            ("/c/Users/Jerry/code", "/c/Users/•/code"),
            ("/home/ada/work and /Users/ada.", "/home/•/work and /Users/•."),
            ("file:///Users/ada/x", "file:///Users/•/x"),
            ("projects/C--Users-jerry-code", "projects/C--Users-•-code"),
            ("host:/home/ada", "host:/home/•"),
        ] {
            assert_eq!(seen(text), shown);
        }
        for left in [
            "src/Users/List.tsx",
            "https://example.com/home/page",
            "https://api.example.com/Users/42",
            "GET /users/42",
            r"C:\Users\Public\Desktop",
            "/home/... and /home/",
            "Users and home",
            "jerry said hello",
        ] {
            assert_eq!(seen(left), left);
        }
        // A name with a space in it, as Windows allows.
        assert!(hidden(r"C:\Users\Ada Byron\x", Some("Ada Byron")).iter().eq([&(9..18)]));
    }

    #[test]
    fn keys_and_passwords_are_hidden() {
        // Put together here, so that nothing in this file looks like a key to a scanner.
        let body = "a1B2c3D4e5F6g7H8i9J0";
        for prefix in PREFIXES {
            assert_eq!(seen(&format!("use {prefix}{body}, then")), "use •, then", "{prefix}");
        }
        for (text, shown) in [
            (format!("Authorization: Bearer {body}"), "Authorization: Bearer •"),
            (format!("export API_KEY={body}\nPORT=8080"), "export API_KEY=•\nPORT=8080"),
            (format!("DB_PASSWORD = \"{body}\""), "DB_PASSWORD = \"•\""),
            (r#"{"password": "hunter22", "user": "ada"}"#.to_owned(), r#"{"password": "•", "user": "ada"}"#),
            ("postgres://ada:hunter2@db.example.com/app".to_owned(), "postgres://•@db.example.com/app"),
            (format!("+{}", body.repeat(4)), "+•"),
        ] {
            let found = seen(&text);
            // The host after a password may be taken for the end of an address: hidden too is fine.
            assert!(found == shown || found == "postgres://•/app", "{found}");
        }
        let begin = format!("-----BEGIN {} KEY-----", "PRIVATE");
        let end = format!("-----END {} KEY-----", "PRIVATE");
        assert_eq!(seen(&format!("a\n{begin}\nabc\ndef\n{end}\nb")), "a\n•\nb");
        assert_eq!(seen(&format!("{begin}\nabc")), "•", "one still being written");
        // A key is hidden while its reply is still being written.
        assert_eq!(seen(&format!("it is sk-{}", &body[..8])), "it is •");
        for left in [
            "sk-learn and sk-some-long-class-name here",
            "let token = next_token();",
            "MAX_TOKENS=4096",
            "API_KEY=$OTHER_KEY_NAME",
            "if KEY == other_value",
            "password: String,",
            "token: 12345678",
            "const KEY: &str = \"theme\";",
            "da39a3ee5e6b4b0d3255bfef95601890afd80709",
        ] {
            assert_eq!(seen(left), left);
        }
    }

    #[test]
    fn public_addresses_are_hidden_and_this_network_is_not() {
        assert_eq!(seen("ssh root@93.184.216.34."), "ssh root@•.");
        assert_eq!(seen("http://93.184.216.34:8080/"), "http://•:8080/");
        assert_eq!(seen("from 2a02:1810:4f0::12 port 22"), "from • port 22");
        for left in [
            "127.0.0.1:3000 192.168.1.4 10.0.0.2 0.0.0.0",
            "version 1.2.3 and v1.2.3.4 and 0.1.2.3",
            "10:30:15 and std::fmt::Debug and ::1 and fe80::1",
            "2001:db8::1",
            "chrome 131.0.6778.85",
        ] {
            assert_eq!(seen(left), left);
        }
    }

    #[test]
    fn any_text_is_read_safely_and_quickly() {
        let pieces =
            ["é", "@", "/Users/", "home/", "sk-", "=", "\"", ":", "://", ".", "1", "-----BEGIN ", "PASSWORD", "é@é"];
        let mut seed = 7usize;
        for _ in 0..4000 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                text.push_str(pieces[(seed >> 16) % pieces.len()]);
            }
            let ranges = hidden(&text, Some("é"));
            assert!(ranges.iter().all(|range| range.start < range.end && text.get(range.clone()).is_some()), "{text}");
            assert!(ranges.windows(2).all(|two| two[0].end < two[1].start), "{text}");
        }
        let started = std::time::Instant::now();
        for piece in ["@a", "1.", "a:", "://", "PASSWORD=\"", "/Users", "A1a", "-----BEGIN "] {
            let _ = hidden(&piece.repeat(40_000), Some("jerry"));
        }
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
