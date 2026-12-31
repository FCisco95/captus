//! Which parts of recognised text look like secrets. Pure rules on text: nothing is read from the
//! screen, stored or logged here.
//!
//! A hit that was not a secret costs one undo; a missed one can leak. So the rules lean towards
//! hiding, but leave out what fills ordinary screens: paths, UUIDs, git hashes, dates, names in code.

use std::ops::Range;

/// A part of one line, as byte positions.
pub type Hit = (usize, Range<usize>);

/// How keys and tokens of well-known services begin, and how much must follow.
const PREFIXES: [(&str, usize); 32] = [
    ("sk-ant-", 10),
    ("sk-proj-", 10),
    ("sk_live_", 10),
    ("sk_test_", 10),
    ("rk_live_", 10),
    ("rk_test_", 10),
    ("whsec_", 10),
    ("ghp_", 10),
    ("gho_", 10),
    ("ghu_", 10),
    ("ghs_", 10),
    ("ghr_", 10),
    ("github_pat_", 10),
    ("glpat-", 10),
    ("npm_", 20),
    ("pypi-", 20),
    ("hf_", 16),
    ("xoxb-", 8),
    ("xoxp-", 8),
    ("xoxa-", 8),
    ("xoxr-", 8),
    ("xoxs-", 8),
    ("xapp-", 8),
    ("AKIA", 12),
    ("ASIA", 12),
    ("AIza", 20),
    ("ya29.", 16),
    ("SG.", 20),
    ("sbp_", 16),
    ("dop_v1_", 16),
    ("eyJ", 20),
    ("sk-", 16),
];

/// Names whose value is hidden even when it is a plain word.
const PASSWORDS: [&str; 12] = [
    "password", "passwd", "passphrase", "passcode", "pwd", "pass", "palavra-passe", "senha", "contraseña",
    "mot de passe", "passwort", "kennwort",
];

/// Names whose value is hidden when it looks made up by a machine.
const KEYS: [&str; 20] = [
    "secret", "token", "api key", "api_key", "api-key", "apikey", "access key", "access_key", "access-key", "accesskey",
    "secret key", "secret_key", "secret-key", "secretkey", "private key", "private_key", "privatekey", "signing_key",
    "encryption_key", "auth_key",
];

/// What follows "password:" in code and forms without being one.
const NOT_VALUES: [&str; 22] = [
    "string", "str", "text", "none", "null", "nil", "undefined", "true", "false", "bool", "boolean", "required",
    "optional", "option", "number", "varchar", "hidden", "forgot", "changed", "incorrect", "invalid", "wrong",
];

/// Common words that are in no list of recovery words.
const NOT_SEED: [&str; 16] = [
    "the", "and", "for", "from", "are", "was", "has", "not", "but", "your", "with", "its", "were", "which", "they", "our",
];

pub fn find(lines: &[String]) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let mut found = Vec::new();
        prefixes(line, &mut found);
        random_runs(line, &mut found);
        emails(line, &mut found);
        cards(line, &mut found);
        ibans(line, &mut found);
        named_values(line, &mut found);
        url_logins(line, &mut found);
        // A long key that wraps goes on at the start of the next line.
        let mut wraps = found.iter().any(|r| r.len() >= 20 && r.end >= line.trim_end().len() && !line[r.clone()].contains(['@', ' ']));
        hits.extend(found.into_iter().map(|r| (i, r)));
        for (below, next) in lines.iter().enumerate().skip(i + 1) {
            let first = next.split_whitespace().next().unwrap_or("");
            let mixed = first.contains(|c: char| c.is_ascii_digit()) && first.contains(|c: char| c.is_ascii_alphabetic());
            if !wraps || first.len() < 6 || !mixed || !first.chars().all(in_run) {
                break;
            }
            let start = next.len() - next.trim_start().len();
            hits.push((below, start..start + first.len()));
            // A token can fill several lines: go on while it takes the whole line.
            wraps = first.len() >= 20 && first.len() == next.trim().len();
        }
    }
    private_keys(lines, &mut hits);
    seed_phrases(lines, &mut hits);
    hits
}

const fn in_run(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '=' | '.')
}

/// Where a run of characters that pass `keep` ends, from `start`.
fn run_end(line: &str, start: usize, keep: impl Fn(char) -> bool) -> usize {
    line[start..].find(|c| !keep(c)).map_or(line.len(), |n| start + n)
}

/// The last character before `at` and the first from `at` on.
fn before(line: &str, at: usize) -> Option<char> {
    line[..at].chars().next_back()
}

fn prefixes(line: &str, out: &mut Vec<Range<usize>>) {
    for (prefix, more) in PREFIXES {
        for (start, _) in line.match_indices(prefix) {
            if before(line, start).is_some_and(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let end = run_end(line, start, in_run);
            let rest = &line[start + prefix.len()..end];
            // A name such as "sk-learn-compatible" has no digits or capitals.
            let made_up = rest.contains(|c: char| c.is_ascii_digit() || c.is_ascii_uppercase());
            if rest.len() >= more && made_up {
                out.push(start..end);
            }
        }
    }
}

/// Long strings of mixed characters that nobody typed.
fn random_runs(line: &str, out: &mut Vec<Range<usize>>) {
    let lower = line.to_ascii_lowercase();
    let mut at = 0;
    while at < line.len() {
        let start = match line[at..].find(|c: char| c.is_ascii_alphanumeric()) {
            Some(n) => at + n,
            None => break,
        };
        let end = run_end(line, start, |c| c.is_ascii_alphanumeric());
        at = end;
        let part = &line[start..end];
        let hash = is_hash(part) && {
            // Published checksums, commits and wallet addresses are no secrets.
            let lead = &lower[..start];
            let named = lead.ends_with("sha256:") || lead.ends_with("sha256-") || lead.ends_with("sha1:") || lead.ends_with("md5:");
            let commit = part.len() == 40 && ["commit", "merge", "head", "origin/", "refs/", "parent", "tree"].iter().any(|w| lower.contains(w));
            let address = part.starts_with("0x") && part.len() == 42;
            !named && !commit && !address
        };
        if !hash && !looks_random(part) {
            continue;
        }
        // Take the rest of the run too: base64 has other signs in it. Stop at a path or name.
        let from = line[..start].rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+'))).map_or(0, |n| {
            n + line[n..].chars().next().map_or(1, char::len_utf8)
        });
        out.push(from..run_end(line, end, in_run));
    }
}

/// 32 or more hexadecimal digits, perhaps after "0x".
fn is_hash(part: &str) -> bool {
    let digits = part.strip_prefix("0x").unwrap_or(part);
    digits.len() >= 32
        && digits.chars().all(|c| c.is_ascii_hexdigit())
        && digits.contains(|c: char| c.is_ascii_digit())
        && digits.contains(|c: char| c.is_ascii_alphabetic())
}

/// Names in code have whole words between the capitals and digits; random strings do not.
fn looks_random(part: &str) -> bool {
    if part.len() < 20 {
        return false;
    }
    let (mut digit_runs, mut lower_runs, mut lowers, mut uppers) = (0, 0, 0, 0);
    let mut last = ' ';
    for c in part.chars() {
        if c.is_ascii_digit() {
            digit_runs += usize::from(!last.is_ascii_digit());
        } else if c.is_ascii_lowercase() {
            lowers += 1;
            lower_runs += usize::from(!last.is_ascii_lowercase());
        } else {
            uppers += 1;
        }
        last = c;
    }
    let choppy = lowers * 10 < lower_runs * 27;
    if uppers > 0 && lowers > 0 {
        digit_runs >= 2 && choppy
    } else {
        // One case only: ask for more digits spread through it. Hexadecimal is judged by `is_hash`.
        let hex = part.chars().all(|c| c.is_ascii_hexdigit());
        !hex && part.len() >= 24 && digit_runs >= 4 && (choppy || uppers > 0)
    }
}

fn emails(line: &str, out: &mut Vec<Range<usize>>) {
    for (at, _) in line.match_indices('@') {
        let local = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-');
        let start = line[..at].char_indices().rev().take_while(|(_, c)| local(*c)).last().map_or(at, |(i, _)| i);
        let end = run_end(line, at + 1, |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
        let domain = line[at + 1..end].trim_end_matches(['.', '-']);
        let Some((name, top)) = domain.rsplit_once('.') else { continue };
        let is_file = ["png", "jpg", "jpeg", "svg", "gif", "webp"].contains(&top.to_ascii_lowercase().as_str());
        let is_top = top.len() >= 2 && top.chars().all(|c| c.is_ascii_alphabetic());
        // "git@host" is how repositories are named, the same for everyone.
        if start < at && !name.is_empty() && is_top && !is_file && &line[start..at] != "git" {
            out.push(start..at + 1 + domain.len());
        }
    }
}

fn cards(line: &str, out: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_digit() || (at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'.')) {
            at += 1;
            continue;
        }
        // Groups of digits with one space or hyphen between them.
        let mut groups: Vec<Range<usize>> = Vec::new();
        let mut from = at;
        loop {
            let end = run_end(line, from, |c| c.is_ascii_digit());
            groups.push(from..end);
            let joined = bytes.get(end).is_some_and(|b| matches!(b, b' ' | b'-')) && bytes.get(end + 1).is_some_and(u8::is_ascii_digit);
            if !joined {
                break;
            }
            from = end + 1;
        }
        let last = groups.last().map_or(at, |g| g.end);
        for first in 0..groups.len() {
            let sizes: Vec<usize> = groups[first..].iter().map(ExactSizeIterator::len).collect();
            let count = if (15..=19).contains(&sizes[0]) {
                1
            } else if sizes.starts_with(&[4, 4, 4, 4]) {
                4
            } else if sizes.starts_with(&[4, 6, 5]) {
                3
            } else {
                continue;
            };
            let range = groups[first].start..groups[first + count - 1].end;
            let digits: Vec<u32> = line[range.clone()].chars().filter_map(|c| c.to_digit(10)).collect();
            if (2..=6).contains(&digits[0]) && luhn(&digits) {
                out.push(range);
            }
        }
        at = last.max(at + 1);
    }
}

fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { *d } else { d * 2 / 10 + d * 2 % 10 })
        .sum();
    sum % 10 == 0
}

fn ibans(line: &str, out: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    for start in 0..bytes.len().saturating_sub(14) {
        let head = &bytes[start..start + 4];
        let begins = head[0].is_ascii_uppercase() && head[1].is_ascii_uppercase() && head[2].is_ascii_digit() && head[3].is_ascii_digit();
        if !begins || (start > 0 && bytes[start - 1].is_ascii_alphanumeric()) {
            continue;
        }
        let mut compact = Vec::new();
        let mut best = None;
        let mut at = start;
        while let Some(&b) = bytes.get(at) {
            if b.is_ascii_digit() || b.is_ascii_uppercase() {
                compact.push(b);
            } else if b != b' ' || bytes.get(at - 1) == Some(&b' ') {
                break;
            }
            if compact.len() > 34 {
                break;
            }
            let ends = !bytes.get(at + 1).is_some_and(u8::is_ascii_alphanumeric);
            if b != b' ' && ends && compact.len() >= 15 && iban_adds_up(&compact) {
                best = Some(at + 1);
            }
            at += 1;
        }
        if let Some(end) = best {
            out.push(start..end);
        }
    }
}

fn iban_adds_up(iban: &[u8]) -> bool {
    let rest = iban[4..].iter().chain(&iban[..4]).fold(0u32, |rest, &b| {
        if b.is_ascii_digit() {
            (rest * 10 + u32::from(b - b'0')) % 97
        } else {
            (rest * 100 + u32::from(b - b'A') + 10) % 97
        }
    });
    rest == 1
}

/// "password: value", `API_KEY="value"`, "Bearer value".
fn named_values(line: &str, out: &mut Vec<Range<usize>>) {
    // Only ASCII changes case, so positions stay the same.
    let lower = line.to_ascii_lowercase();
    let ends_with = |name: &str, label: &str| {
        // "compass" does not end in "pass", but "DB_PASS" does.
        name.strip_suffix(label).is_some_and(|lead| label.len() > 4 || !lead.ends_with(|c: char| c.is_alphabetic()))
    };
    for (at, sign) in line.match_indices([':', '=']) {
        let after = &line[at + 1..];
        if after.starts_with(['=', '>', ':', '/']) || line[..at].ends_with(['=', '!', '<', '>', ':']) {
            continue; // a comparison, an arrow or an address
        }
        let name = lower[..at].trim_end_matches([' ', '"', '\'', '`', '*', '_', '?']);
        let password = PASSWORDS.iter().any(|p| ends_with(name, p));
        let key = KEYS.iter().any(|k| ends_with(name, k));
        if !password && !key {
            continue;
        }
        let value_at = at + sign.len() + (after.len() - after.trim_start_matches([' ', '"', '\'', '`', '*']).len());
        if name.ends_with("passphrase") {
            let end = line.trim_end().len();
            if end > value_at + 3 {
                out.push(value_at..end);
            }
            continue;
        }
        let end = run_end(line, value_at, |c| !c.is_whitespace());
        let value = line[value_at..end].trim_end_matches([',', ';', '"', '\'', '`']);
        if is_value(value, password) {
            out.push(value_at..value_at + value.len());
        }
    }
    let basic = lower.match_indices("basic ").filter(|_| lower.contains("authorization"));
    for (at, word) in lower.match_indices("bearer ").chain(basic) {
        let start = at + word.len();
        let end = run_end(line, start, in_run);
        if end - start >= 16 && line[start..end].contains(|c: char| c.is_ascii_digit()) {
            out.push(start..end);
        }
    }
    // A form: the name on the left, one value on the right, nothing between them.
    for label in PASSWORDS {
        let Some(rest) = lower.trim_start().strip_prefix(label) else { continue };
        let start = line.len() - rest.trim_start().len();
        let value = line[start..].trim_end();
        let one = rest.starts_with(' ') && !value.contains(' ') && value.len() >= 6;
        if one && value.contains(|c: char| c.is_ascii_digit()) && is_value(value, true) {
            out.push(start..start + value.len());
        }
    }
}

fn is_value(value: &str, password: bool) -> bool {
    let lower = value.to_ascii_lowercase();
    let code = value.contains(['(', ')']) && value.chars().all(|c| c.is_alphanumeric() || "()._&*".contains(c));
    let placeholder = value.starts_with(['<', '{', '[', '$', '&'])
        || lower.contains("process.env")
        || lower.starts_with("os.")
        || lower.starts_with("env.")
        || value.chars().all(|c| matches!(c, '*' | '•' | '●' | '.' | '·' | '-' | '_'));
    // `password: user.password` hands a value on, it does not show one.
    let passed_on = PASSWORDS.iter().filter(|p| p.len() > 4).any(|p| lower == *p || lower.ends_with(&format!(".{p}")));
    if code || placeholder || passed_on || NOT_VALUES.contains(&lower.trim_end_matches(['.', '!', '?', ')', '|'])) {
        return false;
    }
    if password {
        value.chars().count() >= 4
    } else {
        value.len() >= 8 && value.contains(|c: char| c.is_ascii_digit()) && value.contains(|c: char| c.is_ascii_alphabetic())
    }
}

/// `https://name:password@host`
fn url_logins(line: &str, out: &mut Vec<Range<usize>>) {
    for (at, sign) in line.match_indices("://") {
        let start = at + sign.len();
        let end = run_end(line, start, |c| !c.is_whitespace() && c != '/' && c != '"' && c != '\'');
        let Some((login, _)) = line[start..end].rsplit_once('@') else { continue };
        if login.split_once(':').is_some_and(|(_, password)| !password.is_empty() && !password.starts_with(['$', '<', '{'])) {
            out.push(start..start + login.len());
        }
    }
}

/// Everything from BEGIN to END, or as far as it can be seen.
fn private_keys(lines: &[String], out: &mut Vec<Hit>) {
    let mut inside = false;
    for (i, line) in lines.iter().enumerate() {
        let marker = line.contains("PRIVATE KEY");
        if marker && line.contains("BEGIN") {
            inside = true;
        }
        if !inside {
            continue;
        }
        let text = line.trim();
        // The end may be cut off or misread: stop at the first line that is no part of a key.
        let part = marker || text.is_empty() || text.contains(": ") || text.split(' ').all(|w| w.len() >= 8 || w.ends_with('='))
            // Text beside the key, such as a list of files, can share its line.
            || text.split(' ').any(|w| w.len() >= 40 && w.chars().all(in_run));
        if !part && text.split(' ').count() > 2 {
            inside = false;
            continue;
        }
        if !text.is_empty() {
            out.push((i, 0..line.len()));
        }
        if marker && line.contains("END") {
            inside = false;
        }
    }
}

/// 12 to 24 plain words on their own: the recovery phrase of a wallet. It may be numbered.
fn seed_phrases(lines: &[String], out: &mut Vec<Hit>) {
    let count = |line: &str| -> Option<usize> {
        let mut words = 0;
        let mut numbers = 0;
        for word in line.split_whitespace() {
            let bare = word.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ')' | ':'));
            numbers += usize::from(bare.len() < word.len());
            if bare.is_empty() {
                continue;
            }
            if !(3..=8).contains(&bare.len()) || !bare.chars().all(|c| c.is_ascii_lowercase()) || NOT_SEED.contains(&bare) {
                return None;
            }
            words += 1;
        }
        // One or two words on a line are a menu or a list of files, unless they are numbered.
        (words > 0 && (words >= 3 || numbers == words)).then_some(words)
    };
    let mut start = 0;
    while start < lines.len() {
        let block: Vec<usize> = lines[start..].iter().map_while(|line| count(line)).collect();
        if matches!(block.iter().sum::<usize>(), 12 | 15 | 18 | 21 | 24) {
            out.extend((start..start + block.len()).map(|i| (i, 0..lines[i].len())));
        }
        start += block.len() + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is hidden in one line, widest first when parts overlap.
    fn hidden(text: &str) -> Vec<String> {
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let mut parts: Vec<String> = find(&lines).into_iter().map(|(i, r)| lines[i][r].to_string()).collect();
        parts.sort_by_key(|p| std::cmp::Reverse(p.len()));
        parts.dedup();
        parts
    }

    fn hides(text: &str, secret: &str) {
        let parts = hidden(text);
        assert!(parts.iter().any(|p| p.contains(secret)), "{secret:?} stays visible in {text:?}: {parts:?}");
    }

    // The samples are put together here, so that no scanner takes this file for a leak.
    #[test]
    fn keys_and_tokens() {
        let tail = "a1B2c3D4e5F6g7H8i9J0k1L2";
        for prefix in ["sk-", "sk-ant-api03-", "sk_live_", "ghp_", "github_pat_", "xoxb-", "glpat-", "AIza", "eyJ"] {
            let key = format!("{prefix}{tail}");
            hides(&format!("KEY={key} # mine"), &key);
            hides(&format!("use \"{key}\", then"), &key);
        }
        let id = format!("AKIA{}", "IOSFODNN7EXAMPLE");
        hides(&format!("aws {id}"), &id);
        let jwt = format!("eyJ{tail}.eyJ{tail}.{tail}-_x");
        hides(&format!("Authorization: Bearer {jwt}"), &jwt);
    }

    #[test]
    fn long_mixed_strings() {
        hides("value 9f86d081884c7d659a2feaa0c55ad015", "9f86d081884c7d659a2feaa0c55ad015");
        hides("x = q7Rk2LmZ9vTb4XwN8cHs", "q7Rk2LmZ9vTb4XwN8cHs");
        hides("k: mZ3+q7Rk2LmZ9vTb4XwN8cHs/9a==", "+q7Rk2LmZ9vTb4XwN8cHs/9a==");
    }

    #[test]
    fn a_key_that_wraps_is_hidden_on_both_lines() {
        let text = format!("ghp_{}\nk9L8m7 and more", "a1B2c3D4e5F6g7H8i9J0");
        assert!(hidden(&text).contains(&"k9L8m7".to_string()));
        // The middle line is too broken up by signs to be found by itself.
        let text = format!("ghp_{}\nab1-cd2_ef3-gh4_ij5-kl6\nk9L8m7", "a1B2c3D4e5F6g7H8i9J0");
        assert!(hidden("ab1-cd2_ef3-gh4_ij5-kl6").is_empty());
        assert_eq!(hidden(&text).len(), 3);
    }

    #[test]
    fn people_and_money() {
        assert_eq!(hidden("Write to ana.silva+x@example.co.uk."), ["ana.silva+x@example.co.uk"]);
        assert_eq!(hidden("Card 4242 4242 4242 4242 exp 12/29"), ["4242 4242 4242 4242"]);
        assert_eq!(hidden("378282246310005"), ["378282246310005"]);
        assert_eq!(hidden("Pay GB82 WEST 1234 5698 7654 32 today"), ["GB82 WEST 1234 5698 7654 32"]);
        assert_eq!(hidden("PT50000201231234567890154"), ["PT50000201231234567890154"]);
        assert!(hidden("4242 4242 4242 4241").is_empty());
        assert!(hidden("GB83 WEST 1234 5698 7654 32").is_empty());
    }

    #[test]
    fn named_passwords() {
        assert_eq!(hidden("password: hunter2"), ["hunter2"]);
        assert_eq!(hidden("DB_PASS='s3cret!',"), ["s3cret!"]);
        assert_eq!(hidden("Senha: abacaxi"), ["abacaxi"]);
        assert_eq!(hidden("Password  Tr0ub4dor"), ["Tr0ub4dor"]);
        assert_eq!(hidden("client_secret = \"ab12cd34ef\""), ["ab12cd34ef"]);
        assert_eq!(hidden("SECRET_KEY = 'my-app-77-x'"), ["my-app-77-x"]);
        assert_eq!(hidden("Authorization: Basic YWxhZGRpbjpvcGVu1XNl"), ["YWxhZGRpbjpvcGVu1XNl"]);
        assert_eq!(hidden("Passphrase: correct horse battery"), ["correct horse battery"]);
        hides("postgres://app:pa55word@db.local:5432/x", "app:pa55word");
    }

    #[test]
    fn private_key_blocks() {
        let text = format!("before it\n-----BEGIN {0}-----\nMIIEvQIBADANBgkqhkiG9w0BAQ\nab3=\n-----END {0}-----\nafter it", "PRIVATE KEY");
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let mut hit: Vec<usize> = find(&lines).into_iter().map(|h| h.0).collect();
        hit.dedup();
        hit.sort_unstable();
        hit.dedup();
        assert_eq!(hit, [1, 2, 3, 4]);

        let row = "abcdefgh/".repeat(6);
        let text = format!("-----BEGIN {0}-----\nsrc main.ts 2 {row}\nold notes.md 3 {row}\nthese are other words", "PRIVATE KEY");
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let hit: Vec<usize> = find(&lines).into_iter().map(|h| h.0).collect();
        assert!(hit.contains(&1) && hit.contains(&2) && !hit.contains(&3), "{hit:?}");
    }

    #[test]
    fn recovery_phrases() {
        let words = "abandon ability able about above absent absorb abstract absurd abuse access accident";
        assert_eq!(hidden(words), [words]);
        assert_eq!(hidden("1. abandon 2. ability 3. able\n4. about 5. above 6. absent\n7. absorb 8. abstract 9. absurd\n10. abuse 11. access 12. accident").len(), 4);
        assert!(hidden("take these words and see that they are not the same for your phrase").is_empty());
    }

    #[test]
    fn ordinary_screens_stay_as_they_are() {
        for text in [
            "/Users/someone/code/project2/src-tauri/src/capture/macos.rs:120",
            "C:\\Program Files\\App 2\\bin\\tool64.exe",
            "be46a6e Text copied on purpose stays on the clipboard",
            "commit 4b825dc642cb6eb9a060e54bf8d69288fbee4904",
            "https://example.com/item/123e4567-e89b-12d3-a456-426614174000?tab=2",
            "2026-12-31 21:46:45.123 +0000",
            "Call +351 912 345 678 or (555) 010-9999",
            "let sha256ToBase64Encoded = getUserById2FromDatabase(user_id);",
            "VNRecognizeTextRequestRevision3 kCGImageAlphaNoneSkipLast",
            "password: string;",
            "const token = getToken();",
            "password: user.password,",
            "if password == other",
            "Password: ********",
            "compass: north",
            "max tokens: 200000",
            "git@github.com:someone/project.git",
            "icon@2x.png react@18.2.0 @tauri-apps/api",
            "claude-opus-4-5-20251101 sk-learn-compatible-things",
            "Pictures/Captus 2026-12-31 at 21.46.45.png",
            "1767217605123 4242",
            "",
        ] {
            assert!(hidden(text).is_empty(), "{text:?} -> {:?}", hidden(text));
        }
    }

    #[test]
    fn letters_of_any_script_do_not_break_it() {
        for text in ["é@ü.com ção: çã", "パスワード: 秘密 password：x", "contraseña: ñandú1", "€@", "://", "password:", "=:=:", "Bearer "] {
            hidden(text);
        }
        assert_eq!(hidden("contraseña: ñandú1"), ["ñandú1"]);
    }
}
