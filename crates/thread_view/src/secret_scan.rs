use std::{collections::HashSet, ops::Range};

use protocol::secret_name;

// More than this is a log or a file, not something written for the agent.
const MAX_TEXT: usize = 100_000;

// How a known service's keys start, and what they're usually called.
const PREFIXES: [(&str, &str); 45] = [
    ("sk-ant-", "ANTHROPIC_API_KEY"),
    ("sk-proj-", "OPENAI_API_KEY"),
    ("sk-svcacct-", "OPENAI_API_KEY"),
    ("sk-or-", "OPENROUTER_API_KEY"),
    ("sk-", "API_KEY"),
    ("sk_live_", "STRIPE_SECRET_KEY"),
    ("sk_test_", "STRIPE_SECRET_KEY"),
    ("rk_live_", "STRIPE_RESTRICTED_KEY"),
    ("rk_test_", "STRIPE_RESTRICTED_KEY"),
    ("whsec_", "WEBHOOK_SECRET"),
    ("ghp_", "GITHUB_TOKEN"),
    ("gho_", "GITHUB_TOKEN"),
    ("ghu_", "GITHUB_TOKEN"),
    ("ghs_", "GITHUB_TOKEN"),
    ("ghr_", "GITHUB_TOKEN"),
    ("github_pat_", "GITHUB_TOKEN"),
    ("glpat-", "GITLAB_TOKEN"),
    ("AKIA", "AWS_ACCESS_KEY_ID"),
    ("ASIA", "AWS_ACCESS_KEY_ID"),
    ("AIza", "GOOGLE_API_KEY"),
    ("GOCSPX-", "GOOGLE_CLIENT_SECRET"),
    ("xoxb-", "SLACK_BOT_TOKEN"),
    ("xoxp-", "SLACK_TOKEN"),
    ("xapp-", "SLACK_APP_TOKEN"),
    ("npm_", "NPM_TOKEN"),
    ("hf_", "HF_TOKEN"),
    ("pypi-", "PYPI_TOKEN"),
    ("SG.", "SENDGRID_API_KEY"),
    ("re_", "RESEND_API_KEY"),
    ("dop_v1_", "DIGITALOCEAN_TOKEN"),
    ("shpat_", "SHOPIFY_ACCESS_TOKEN"),
    ("shpss_", "SHOPIFY_API_SECRET"),
    ("lin_api_", "LINEAR_API_KEY"),
    ("ntn_", "NOTION_TOKEN"),
    ("gsk_", "GROQ_API_KEY"),
    ("xai-", "XAI_API_KEY"),
    ("sbp_", "SUPABASE_ACCESS_TOKEN"),
    ("sb_secret_", "SUPABASE_SECRET_KEY"),
    ("r8_", "REPLICATE_API_TOKEN"),
    ("figd_", "FIGMA_TOKEN"),
    ("PMAK-", "POSTMAN_API_KEY"),
    ("phx_", "POSTHOG_API_KEY"),
    ("fal_", "FAL_KEY"),
    ("tvly-", "TAVILY_API_KEY"),
    ("eyJ", "JWT"),
];

const SCHEMES: [(&str, &str); 11] = [
    ("postgres://", "DATABASE_URL"),
    ("postgresql://", "DATABASE_URL"),
    ("mysql://", "DATABASE_URL"),
    ("mariadb://", "DATABASE_URL"),
    ("mongodb://", "MONGODB_URI"),
    ("mongodb+srv://", "MONGODB_URI"),
    ("redis://", "REDIS_URL"),
    ("rediss://", "REDIS_URL"),
    ("amqp://", "AMQP_URL"),
    ("amqps://", "AMQP_URL"),
    ("libsql://", "DATABASE_URL"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub name: String,
    pub value: String,
    // What a mention goes in place of: the value, or the whole line when it only sets it.
    pub ranges: Vec<Range<usize>>,
}

struct Hit {
    value: Range<usize>,
    name: &'static str,
}

// The keys, tokens and passwords in a pasted text, in order. Asking about something that isn't
// one is worse than missing one, so a value has to look the part.
pub(crate) fn scan(text: &str) -> Vec<Found> {
    if text.len() > MAX_TEXT {
        return Vec::new();
    }
    let mut hits: Vec<Hit> = Vec::new();
    for hit in (private_keys(text).into_iter())
        .chain(connection_urls(text))
        .chain(tokens(text))
        .chain(assigned(text))
    {
        let overlaps =
            |other: &Hit| hit.value.start < other.value.end && other.value.start < hit.value.end;
        if !hits.iter().any(overlaps) {
            hits.push(hit);
        }
    }
    if hits.is_empty() {
        hits.extend(alone(text));
    }
    hits.sort_by_key(|hit| hit.value.start);

    let mut found: Vec<Found> = Vec::new();
    let mut taken = HashSet::new();
    for hit in hits {
        let assignment = Assignment::before(text, hit.value.start);
        let range = (assignment.as_ref())
            .and_then(|assignment| assignment.line(text, &hit.value))
            .unwrap_or(hit.value.clone());
        let mut value = text[hit.value].to_owned();
        // OpenSSH doesn't read a key without it.
        if value.starts_with("-----BEGIN") {
            value.push('\n');
        }
        if let Some(same) = found.iter_mut().find(|found| found.value == value) {
            same.ranges.push(range);
            continue;
        }
        let name = (assignment.and_then(|assignment| secret_name(assignment.name)))
            .unwrap_or_else(|| hit.name.to_owned());
        let name = (1..)
            .map(|n| match n {
                1 => name.clone(),
                n => format!("{name}_{n}"),
            })
            .find(|name| taken.insert(name.clone()))
            .unwrap_or(name);
        found.push(Found {
            name,
            value,
            ranges: vec![range],
        });
    }
    found
}

// `NAME=` or `"NAME": ` right before a value.
struct Assignment<'a> {
    start: usize,
    name: &'a str,
    equals: bool,
}

impl<'a> Assignment<'a> {
    fn before(text: &'a str, value: usize) -> Option<Self> {
        let quote = |text: &'a str| text.strip_suffix(['"', '\'', '`']).unwrap_or(text);
        let before = quote(&text[..value]).trim_end_matches(' ');
        let equals = before.ends_with('=');
        let before = quote(before.strip_suffix(['=', ':'])?.trim_end_matches(' '));
        let name = before
            .rsplit(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
            .next()?;
        let start = before.len() - name.len();
        let whole = !text[..start].ends_with(|c: char| c.is_alphanumeric() || c == '-');
        (whole && name.len() > 2 && name.starts_with(|c: char| c.is_ascii_uppercase())).then_some(
            Self {
                start,
                name,
                equals,
            },
        )
    }

    // The line, if setting the value is all it does.
    fn line(&self, text: &str, value: &Range<usize>) -> Option<Range<usize>> {
        let start = text[..self.start].rfind('\n').map_or(0, |at| at + 1);
        let end = (text[value.end..].find('\n')).map_or(text.len(), |at| value.end + at);
        let before = text[start..self.start].trim();
        let after = text[value.end..end].trim();
        let after = after.strip_prefix(['"', '\'']).unwrap_or(after);
        let only = self.equals
            && matches!(before, "" | "export" | "set" | "$env:")
            && matches!(after, "" | ";");
        let line = &text[start..end];
        let indent = line.len() - line.trim_start().len();
        only.then(|| start + indent..start + line.trim_end().len())
    }

    fn is_secret(&self) -> bool {
        const SECRET: [&str; 12] = [
            "KEY",
            "SECRET",
            "TOKEN",
            "PASSWORD",
            "PASSWD",
            "PASS",
            "PWD",
            "PAT",
            "APIKEY",
            "CREDENTIAL",
            "CREDENTIALS",
            "PASSPHRASE",
        ];
        // `KEY_PATH` or `TOKEN_TTL` say something about one.
        const ABOUT: [&str; 16] = [
            "PATH", "FILE", "DIR", "NAME", "ID", "TTL", "LENGTH", "SIZE", "COUNT", "EXPIRY",
            "EXPIRES", "URL", "URI", "TYPE", "LIMIT", "PREFIX",
        ];
        let mut words = self.name.split('_');
        let last = self.name.rsplit('_').next().unwrap_or_default();
        words.clone().any(|word| SECRET.contains(&word))
            && !words.any(|word| matches!(word, "PUBLIC" | "PUBLISHABLE"))
            && !ABOUT.contains(&last)
    }

    fn is_password(&self) -> bool {
        self.name.contains("PASS") || self.name.ends_with("PWD")
    }
}

fn private_keys(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("-----BEGIN ") {
        let start = from + at;
        from = start + 1;
        let Some(label) = text[start + 11..].split("-----").next() else {
            break;
        };
        if !label.ends_with("PRIVATE KEY") || label.contains('\n') {
            continue;
        }
        let end = format!("-----END {label}-----");
        if let Some(at) = text[start..].find(&end) {
            from = start + at + end.len();
            hits.push(Hit {
                value: start..from,
                name: "PRIVATE_KEY",
            });
        }
    }
    hits
}

fn connection_urls(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (scheme, name) in SCHEMES {
        for (start, _) in text.match_indices(scheme) {
            if !starts_word(text, start) {
                continue;
            }
            let ends = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>');
            let url = text[start..].split(ends).next().unwrap_or_default();
            let url = url.trim_end_matches([',', ';', ')', '.']);
            let rest = &url[scheme.len()..];
            let Some((login, host)) = rest.split('/').next().and_then(|to| to.rsplit_once('@'))
            else {
                continue;
            };
            let password = login.split_once(':').map_or("", |(_, password)| password);
            let example = matches!(
                password.to_ascii_lowercase().as_str(),
                "" | "password" | "pass" | "postgres" | "root" | "secret" | "pw"
            );
            let host = host.split(':').next().unwrap_or_default();
            let local = matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[");
            if !example && !local && !is_placeholder(password) {
                hits.push(Hit {
                    value: start..start + url.len(),
                    name,
                });
            }
        }
    }
    hits
}

fn tokens(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut from = 0;
    for (start, _) in text.char_indices() {
        if start < from || !starts_word(text, start) {
            continue;
        }
        let rest = &text[start..];
        let Some((prefix, name)) = PREFIXES.iter().find(|(prefix, _)| rest.starts_with(prefix))
        else {
            continue;
        };
        let dots = matches!(*prefix, "eyJ" | "SG.");
        let token = rest
            .split(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-') || dots && c == '.')
            })
            .next()
            .unwrap_or_default()
            .trim_end_matches('.');
        let body = token.get(prefix.len()..).unwrap_or_default();
        let real = match *prefix {
            "eyJ" => token.len() >= 60 && token.split('.').count() == 3,
            "AKIA" | "ASIA" => {
                token.len() == 20
                    && (body.chars()).all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            }
            // Short enough to start an ordinary name too.
            "re_" | "hf_" | "r8_" | "sk-" | "fal_" => {
                has_run(body) && (body.contains(|c: char| c.is_ascii_uppercase()) || is_hex(body))
            }
            _ => has_run(body),
        };
        if real && !is_placeholder(token) {
            from = start + token.len();
            hits.push(Hit {
                value: start..from,
                name,
            });
        }
    }
    hits
}

fn assigned(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (at, _) in text.match_indices(['=', ':']) {
        let rest = &text[at + 1..];
        let start = at + 1 + (rest.len() - rest.trim_start_matches(' ').len());
        let rest = &text[start..];
        let quote = rest
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '`'));
        let start = start + quote.map_or(0, char::len_utf8);
        let value = match quote {
            Some(quote) => text[start..].split([quote, '\n']).next(),
            None => (text[start..].split(char::is_whitespace).next())
                .map(|value| value.trim_end_matches([';', ','])),
        };
        let Some((value, assignment)) = value.zip(Assignment::before(text, start)) else {
            continue;
        };
        let password = assignment.is_password() && assignment.equals;
        let kinds = [
            value.contains(|c: char| c.is_ascii_digit()),
            value.contains(|c: char| c.is_ascii_uppercase()),
            value.contains(|c: char| c.is_ascii_lowercase()),
            value.contains(|c: char| c.is_ascii_punctuation()),
        ];
        let code = value.contains(|c: char| c.is_whitespace() || "$(){}<>[]".contains(c))
            || ["process.env", "://", "import.meta", "os.environ"]
                .iter()
                .any(|part| value.contains(part))
            || value.starts_with(['/', '.', '~', '=']);
        if assignment.is_secret()
            && value.len() >= 8
            && kinds.into_iter().filter(|kind| *kind).count() >= 2
            && (kinds[0] || password)
            && !code
            && !is_placeholder(value)
        {
            hits.push(Hit {
                value: start..start + value.len(),
                name: "SECRET",
            });
        }
    }
    hits
}

// Nothing but one random-looking word, like a key copied from a dashboard.
fn alone(text: &str) -> Option<Hit> {
    let value = text.trim();
    let count = |kind: fn(&char) -> bool| value.chars().filter(kind).count();
    let random = (24..=200).contains(&value.len())
        && (value.chars()).all(|c| c.is_ascii_alphanumeric() || "_-+/=".contains(c))
        && !value.starts_with('/')
        && !value.trim_end_matches('=').contains('=')
        && !is_hex(value)
        && count(char::is_ascii_digit) >= 3
        && count(char::is_ascii_uppercase) >= 3
        && count(char::is_ascii_lowercase) >= 3
        && entropy(value) > 4.;
    // IDs and checksums say what they are: `msg_01X…`, `sha512-…`.
    let labelled = value.split_once(['_', '-']).is_some_and(|(label, _)| {
        (2..=10).contains(&label.len())
            && (label.chars()).all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    });
    let start = text.len() - text.trim_start().len();
    (random && !labelled && !is_placeholder(value)).then(|| Hit {
        value: start..start + value.len(),
        name: "SECRET",
    })
}

fn starts_word(text: &str, at: usize) -> bool {
    !text[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '.'))
}

// What tells a key from words with dashes between them: a long stretch with letters and digits.
fn has_run(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| {
        run.len() >= 12
            && run.contains(|c: char| c.is_ascii_digit())
            && run.contains(|c: char| c.is_ascii_alphabetic())
    })
}

fn is_hex(text: &str) -> bool {
    (text.chars()).all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn is_placeholder(value: &str) -> bool {
    const SIGNS: [&str; 10] = [
        "your",
        "example",
        "xxxx",
        "changeme",
        "change-me",
        "change_me",
        "placeholder",
        "redacted",
        "****",
        "...",
    ];
    let lower = value.to_ascii_lowercase();
    SIGNS.iter().any(|sign| lower.contains(sign))
        || value.chars().collect::<HashSet<_>>().len() <= 3
        || value.contains(['<', '>', '{', '}', '…'])
}

// In bits per character.
fn entropy(text: &str) -> f64 {
    let len = text.len() as f64;
    (text.chars().collect::<HashSet<_>>().into_iter())
        .map(|c| text.matches(c).count() as f64 / len)
        .map(|share| -share * share.log2())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Put together here so secret scanners leave this file alone.
    fn stripe() -> String {
        ["sk_", "live_", "51Hx9fKq2mNp8RtVw3Yz"].concat()
    }

    // Each with what's replaced.
    fn found(text: &str) -> Vec<(String, String, Vec<&str>)> {
        (scan(text).into_iter())
            .map(|found| {
                let ranges = found.ranges.into_iter().map(|range| &text[range]);
                (found.name, found.value, ranges.collect())
            })
            .collect()
    }

    fn one(text: &str) -> (String, String, &str) {
        let mut found = found(text);
        assert_eq!(found.len(), 1, "{text}: {found:?}");
        let (name, value, ranges) = found.remove(0);
        assert_eq!(ranges.len(), 1);
        (name, value, ranges[0])
    }

    #[test]
    fn known_keys_are_found_in_a_sentence() {
        let key = stripe();
        let text = format!("Use {key}, please.");
        assert_eq!(
            one(&text),
            ("STRIPE_SECRET_KEY".into(), key.clone(), key.as_str())
        );
        for (key, name) in [
            (
                ["gh", "p_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8"],
                "GITHUB_TOKEN",
            ),
            (
                ["sk-", "ant-", "api03-Ab1Cd2Ef3Gh4Ij5Kl6-Mn7"],
                "ANTHROPIC_API_KEY",
            ),
            (["sk", "-", "0123456789abcdef0123456789abcdef"], "API_KEY"),
            (["AK", "IA", "Q3EGRT5YHN7UJM9K"], "AWS_ACCESS_KEY_ID"),
            (
                ["S", "G.", "aB3dE5fG7hI9jK1l.mN3oP5qR7sT9uV1w"],
                "SENDGRID_API_KEY",
            ),
        ] {
            let key = key.concat();
            assert_eq!(one(&key), (name.into(), key.clone(), key.as_str()));
        }
        let jwt = [
            "eyJhbGciOiJIUzI1NiJ9",
            "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
            "dozjgNryP4J3jVmNHl0w5N",
        ]
        .join(".");
        let text = format!("curl -H 'Authorization: Bearer {jwt}'");
        assert_eq!(one(&text), ("JWT".into(), jwt.clone(), jwt.as_str()));
    }

    #[test]
    fn a_line_that_only_sets_one_goes_whole() {
        let key = stripe();
        for line in [
            format!("PAYMENTS_KEY={key}"),
            format!("export PAYMENTS_KEY=\"{key}\""),
            format!("PAYMENTS_KEY = '{key}';"),
        ] {
            let text = format!("PORT=3000\n  {line}  \nDEBUG=1");
            assert_eq!(
                one(&text),
                ("PAYMENTS_KEY".into(), key.clone(), line.as_str())
            );
        }
        let text = format!("PAYMENTS_KEY={key} bun test");
        assert_eq!(one(&text).2, key);
        let text = format!("{{ \"PAYMENTS_KEY\": \"{key}\" }}");
        assert_eq!(one(&text), ("PAYMENTS_KEY".into(), key.clone(), &*key));
    }

    #[test]
    fn unknown_values_are_found_by_their_names() {
        assert_eq!(
            one("SESSION_SECRET=9f8e7d6c5b4a").1,
            "9f8e7d6c5b4a".to_owned()
        );
        assert_eq!(one("SMTP_PASSWORD='correct-horse'").1, "correct-horse");
        for text in [
            "NEXT_PUBLIC_API_KEY=9f8e7d6c5b4a",
            "TOKEN_TTL=3600seconds",
            "MAX_TOKENS=100000000a",
            "KEY_PATH=keys/deploy1.pem",
            "SSH_KEY=/home/me/key1",
            "API_KEY=process.env.API_KEY2",
            "API_KEY=${API_KEY_2}",
            "API_KEY=your-api-key-1",
            "API_KEY=<key-number-1>",
            "PASSWORD: required",
            "API_KEY == other_key_1",
            "TOKEN=short1",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
    }

    #[test]
    fn connection_urls_need_a_password_of_their_own() {
        let url = ["postgres://app:", "s3cr3tpw@db.acme.io:5432/app?ssl=1"].concat();
        assert_eq!(one(&url), ("DATABASE_URL".into(), url.clone(), &*url));
        let text = format!("PRIMARY_DB={url}");
        assert_eq!(one(&text), ("PRIMARY_DB".into(), url, &*text));
        for text in [
            "postgres://localhost/app",
            "postgres://app:hunter22@localhost:5432/app",
            "postgres://user:password@db.acme.io/app",
            "redis://cache.acme.io:6379",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
    }

    #[test]
    fn a_private_key_keeps_its_last_line_break() {
        let key =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNz\n-----END OPENSSH PRIVATE KEY-----";
        let text = format!("Deploy with\n{key}\n");
        assert_eq!(one(&text), ("PRIVATE_KEY".into(), format!("{key}\n"), key));
        let public = "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----";
        assert_eq!(found(public), []);
        assert_eq!(found("-----BEGIN PRIVATE KEY-----\ncut off"), []);
    }

    #[test]
    fn a_random_word_counts_only_on_its_own() {
        let key = "wJ4lrXUtn7FEMIk7MDENGbPxRfiCYq2";
        assert_eq!(one(&format!("{key}\n")), ("SECRET".into(), key.into(), key));
        for text in [
            "see wJ4lrXUtn7FEMIk7MDENGbPxRfiCYq2",
            "e8c8a70277fb8fa23d3bc6095fd71a4f2c3e8c8a",
            "01a29b74-d1da-71a9-89ac-d8b5a84f2ece",
            "msg_01XFDUDYJgAACzvnptvVoYEL",
            "sha512-Ab3Cd5Ef7Gh9Ij1Kl3Mn5Op7Qr9St1Uv3",
            "crates/thread_view/src/composer_menu",
            "https://acme.io/Ab3Cd5Ef7Gh9Ij1Kl3Mn5",
            "aVeryLongFunctionNameWithoutDigits",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
    }

    #[test]
    fn ordinary_code_and_prose_have_none() {
        for text in [
            "npm_config_registry=https://registry.npmjs.org",
            "class=\"sk-button-primary-large-2024\"",
            "re_render_component(1234)",
            "Add an API_KEY to .env, then set TOKEN: see the docs",
            "let token = tokens.next().unwrap();",
            "",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
        assert_eq!(scan(&format!("{} {}", stripe(), "x".repeat(MAX_TEXT))), []);
    }

    #[test]
    fn the_same_value_is_one_secret_and_names_dont_clash() {
        let (key, other) = (stripe(), stripe().replace("51", "62"));
        let text = format!("{key} or {other}, not {key}");
        let found = found(&text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].2, [&key, &key]);
        assert_eq!(found[1].0, "STRIPE_SECRET_KEY_2");
    }
}
