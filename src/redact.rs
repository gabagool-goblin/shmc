//! Keeps the Plex token and a login in the server address out of logs and messages.

pub const PLACEHOLDER: &str = "<redacted>";

const KEY: &str = "X-Plex-Token=";
/// mpv logs its request headers at trace level.
const HEADERS: [&str; 2] = ["X-Plex-Token:", "Authorization:"];

pub fn redact_secrets(text: &str) -> String {
    let text = redact_after(text, KEY, |tail| {
        let end = tail.find(|c: char| matches!(c, '&' | '"' | '\'') || c.is_whitespace());
        Some(end.unwrap_or(tail.len()))
    });
    let text = HEADERS.iter().fold(text, |text, header| {
        redact_after(&text, header, |tail| Some(tail.find(['\r', '\n']).unwrap_or(tail.len())))
    });
    // An apostrophe can be part of the password: `Url` does not encode it.
    redact_after(&text, "://", |tail| {
        let end = tail.find(|c: char| matches!(c, '/' | '?' | '#' | '"') || c.is_whitespace());
        tail[..end.unwrap_or(tail.len())].rfind('@')
    })
}

/// For `plex.server` as typed: a login in a mistyped address can hold any character, so
/// everything up to the last `@` is hidden.
pub fn shown_server(server: &str) -> String {
    let start = ["http://", "https://"].iter().find(|s| server.starts_with(**s));
    let (scheme, rest) = server.split_at(start.map_or(0, |s| s.len()));
    match rest.rfind('@') {
        Some(at) => shown_url(&format!("{scheme}{PLACEHOLDER}{}", &rest[at..])),
        None => shown_url(server),
    }
}

/// `secret` is the length of the secret at the start of what follows each `mark`, in any case.
fn redact_after(text: &str, mark: &str, secret: impl Fn(&str) -> Option<usize>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let find = |text: &str| {
        text.as_bytes().windows(mark.len()).position(|w| w.eq_ignore_ascii_case(mark.as_bytes()))
    };
    while let Some(at) = find(rest) {
        let (before, tail) = rest.split_at(at + mark.len());
        out.push_str(before);
        rest = tail;
        if let Some(end) = secret(tail) {
            out.push_str(PLACEHOLDER);
            rest = &tail[end..];
        }
    }
    out.push_str(rest);
    out
}

pub fn shown_url(url: &str) -> String {
    escape_field(&redact_secrets(url))
}

/// A newline in a title must not forge a log line, nor an escape reach the terminal.
pub fn escape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_field_leaves_no_control_characters() {
        let out = escape_field("\u{1b}[31mred\u{7}");
        assert!(!out.chars().any(char::is_control));
        assert!(out.contains("\\u{1b}"));
    }

    #[test]
    fn redacts_every_token_wherever_it_appears() {
        for (input, want) in [
            (
                "GET http://plex:32400/library/parts/1/file.flac?X-Plex-Token=abc123&download=1",
                "GET http://plex:32400/library/parts/1/file.flac?X-Plex-Token=<redacted>&download=1",
            ),
            (
                "a?X-Plex-Token=one&b=2 and b?X-Plex-Token=two\n",
                "a?X-Plex-Token=<redacted>&b=2 and b?X-Plex-Token=<redacted>\n",
            ),
            (
                "http://plex/x?X-Plex-Token=abc123",
                "http://plex/x?X-Plex-Token=<redacted>",
            ),
            ("X-Plex-Token=", "X-Plex-Token=<redacted>"),
        ] {
            assert_eq!(redact_secrets(input), want, "{input}");
        }
    }

    #[test]
    fn redacts_the_token_inside_quotes() {
        assert_eq!(
            redact_secrets(r#"["loadfile","http://plex/x?X-Plex-Token=abc123","replace"]"#),
            r#"["loadfile","http://plex/x?X-Plex-Token=<redacted>","replace"]"#,
            "the closing quote must survive"
        );
        assert_eq!(
            redact_secrets("url 'http://plex/x?X-Plex-Token=abc123'"),
            "url 'http://plex/x?X-Plex-Token=<redacted>'"
        );
    }

    #[test]
    fn redacts_the_login_in_a_url() {
        assert_eq!(
            redact_secrets("GET https://me:hunter2@plex:32400/web?X-Plex-Token=abc: refused"),
            "GET https://<redacted>@plex:32400/web?X-Plex-Token=<redacted> refused"
        );
        assert_eq!(redact_secrets("open 'http://me:p@ss@plex'"), "open 'http://<redacted>@plex'");
        assert_eq!(redact_secrets("GET http://me:pa'ss@plex/x"), "GET http://<redacted>@plex/x");
        for text in ["http://host:32400", "http://host/a@b", "see http://host for a@b"] {
            assert_eq!(redact_secrets(text), text);
        }
    }

    #[test]
    fn redacts_the_headers_that_carry_a_login() {
        for (input, want) in [
            (
                "[ffmpeg] Authorization: Basic bWU6cHc=\r\nHost: plex\n",
                "[ffmpeg] Authorization:<redacted>\r\nHost: plex\n",
            ),
            ("proxy-authorization: Basic bWU6cHc=", "proxy-authorization:<redacted>"),
            ("x-plex-token: abc123", "x-plex-token:<redacted>"),
            (
                "GET http://plex/x?x-plex-token=abc&a=1",
                "GET http://plex/x?x-plex-token=<redacted>&a=1",
            ),
        ] {
            assert_eq!(redact_secrets(input), want);
        }
    }

    #[test]
    fn shown_server_hides_the_login_in_any_spelling() {
        for (server, shown) in [
            ("https://me:hunter2@plex:32400", "https://<redacted>@plex:32400"),
            ("http://me:pa'ss \"x@plex", "http://<redacted>@plex"),
            ("http://me:pa/ss@plex", "http://<redacted>@plex"),
            ("me:hunter2@plex:32400", "<redacted>@plex:32400"),
            ("http:/me:hunter2@plex:32400", "<redacted>@plex:32400"),
            ("http://me:12#abc@plex", "http://<redacted>@plex"),
            ("http://plex?X-Plex-Token=abc", "http://plex?X-Plex-Token=<redacted>"),
            ("http://plex:32400", "http://plex:32400"),
        ] {
            assert_eq!(shown_server(server), shown);
        }
    }

    #[test]
    fn leaves_text_without_a_token_alone() {
        let text = "[0.001][w][cplayer] failed to open http://127.0.0.1:9/x";
        assert_eq!(redact_secrets(text), text);
    }

    #[test]
    fn escape_field_keeps_title_on_one_line() {
        assert_eq!(escape_field("a\nb"), "a\\nb");
        assert_eq!(escape_field("a\r\tb"), "a\\r\\tb");
        assert_eq!(escape_field("Night Mix"), "Night Mix");
    }
}
