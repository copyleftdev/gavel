//! Spots text that looks like it carries a literal secret, so that it is never sent to Jev.
//!
//! Pattern matching only, in the style of repository secret scanners. A secret with no known
//! prefix or field name gets through, and a `$VARIABLE` reference is not a secret.

/// Token prefixes and the shortest body that counts after each.
const PREFIXES: [(&str, usize); 13] = [
    ("sk-", 16),
    ("sk_live_", 16),
    ("rk_live_", 16),
    ("whsec_", 16),
    ("ghp_", 16),
    ("gho_", 16),
    ("ghs_", 16),
    ("github_pat_", 16),
    ("glpat-", 16),
    ("npm_", 24),
    ("xoxb-", 10),
    ("AKIA", 16),
    ("AIza", 20),
];
/// Field names whose literal value is taken to be a secret.
const FIELDS: [&str; 7] = [
    "password", "passwd", "secret", "token", "api_key", "apikey", "api-key",
];
/// The shortest field value, and bearer token, that counts.
const VALUE: usize = 8;
const BEARER: usize = 16;

/// True when the text should not leave the machine.
#[must_use]
pub fn likely(text: &str) -> bool {
    text.contains("PRIVATE KEY-----")
        || prefixed(text)
        || field(&text.to_ascii_lowercase())
        || bearer(text)
        || url_password(text)
}

/// Bytes that can be part of a token.
fn body(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=')
}

fn run_length(text: &str) -> usize {
    text.chars().take_while(|&c| body(c)).count()
}

fn prefixed(text: &str) -> bool {
    PREFIXES.iter().any(|&(prefix, shortest)| {
        text.match_indices(prefix).any(|(at, _)| {
            let (before, rest) = text.split_at(at);
            let starts = !before.ends_with(|c: char| c.is_ascii_alphanumeric());
            starts
                && rest
                    .strip_prefix(prefix)
                    .is_some_and(|t| run_length(t) >= shortest)
        })
    })
}

/// `name=value`, `name: value` or `--name value`, where the value is written out.
fn field(lower: &str) -> bool {
    FIELDS.iter().any(|name| {
        lower.match_indices(name).any(|(at, _)| {
            let rest = lower.split_at(at).1.strip_prefix(name).unwrap_or("");
            // Allow a longer name, such as `token_secret`, and a closing quote.
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
            let rest = rest.trim_start_matches(['"', '\'']);
            let flag = lower.split_at(at).0.ends_with("--");
            let value = match rest.strip_prefix(['=', ':']) {
                Some(v) => v,
                None if flag && rest.starts_with(' ') => rest,
                None => return false,
            };
            literal(value.trim_start_matches([' ', '"', '\'']), VALUE)
        })
    })
}

/// Written out, not a variable, placeholder or command substitution.
fn literal(value: &str, shortest: usize) -> bool {
    !value.starts_with(['$', '{', '<', '*', '-'])
        && value
            .chars()
            .take_while(|&c| body(c) || matches!(c, '!' | '@' | '#' | '%' | '^'))
            .count()
            >= shortest
}

fn bearer(text: &str) -> bool {
    text.match_indices("Bearer ").any(|(at, found)| {
        let rest = text.split_at(at).1.strip_prefix(found).unwrap_or("");
        literal(rest, BEARER)
    })
}

/// `scheme://user:password@host` with the password written out.
fn url_password(text: &str) -> bool {
    text.match_indices("://").any(|(at, found)| {
        let rest = text.split_at(at).1.strip_prefix(found).unwrap_or("");
        let authority = rest.split(['/', ' ', '"', '\'']).next().unwrap_or("");
        authority.rsplit_once('@').is_some_and(|(user, _)| {
            user.split_once(':')
                .is_some_and(|(_, p)| !p.is_empty() && !p.starts_with('$'))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_detector_alone() {
        // One positive per detector, so no `||` in `likely` can become `&&`.
        assert!(likely("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(likely("key sk-abcdefghijklmnop here"));
        assert!(likely("password=hunter2hunter2"));
        assert!(likely("Authorization: Bearer abcdefghijklmnopqrst"));
        assert!(likely("https://user:hunter2@example.com/x"));
        assert!(!likely("plain log line: disk 93% full on node7"));
    }

    #[test]
    fn prefixes() {
        assert!(prefixed("sk-abcdefghijklmnop"));
        assert!(!prefixed("sk-abcdefghijklmno")); // 15 after the prefix
        assert!(!prefixed("sk-abcdefgh ijklmnopqr")); // a space ends the token
        assert!(!prefixed("risk-abcdefghijklmnopqrstu")); // inside a word
        assert!(prefixed("(sk-abcdefghijklmnop)"));
        assert_eq!(run_length("ab_c-d.e/f+g=h i"), 14);
        assert_eq!(run_length(" ab"), 0);
        assert!(!body(' ') && !body('@') && body('Z'));
    }

    #[test]
    fn fields() {
        assert!(field("password_hash=abcdefghij")); // a longer name
        assert!(field("\"token\": \"abcdefghij\""));
        assert!(field("--token abcdefghij"));
        assert!(!field("token abcdefghij")); // a word, not a flag
        assert!(!field("password=abc")); // too short
        assert!(!field("password=$secret_value"));
        assert!(!field("password=-abcdefghijk"));
        assert!(!field("password"));
    }

    #[test]
    fn literals_and_bearer() {
        assert!(literal("abcdefgh", 8));
        assert!(!literal("abcdefg", 8));
        assert!(!literal("-abcdefghij", 8));
        assert!(!literal("${abcdefghij}", 8));
        assert!(bearer("Bearer abcdefghijklmnop"));
        assert!(!bearer("Bearer $TOKEN_FROM_ENVIRONMENT"));
    }

    #[test]
    fn url_passwords() {
        assert!(url_password("https://user:hunter2@host"));
        assert!(!url_password("https://user:@host"));
        assert!(!url_password("https://user:$PASS@host"));
        assert!(!url_password("https://user@host"));
        assert!(!url_password("https://host/a:b@c"));
    }
}
