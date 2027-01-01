//! Texts for people to read: the privacy policy, and what changed in each version, from the releases on GitHub or the ones built in when GitHub can't be reached.
use anyhow::{Context, Result};
use serde_json::Value;

const BUILT_IN: &str = include_str!("../../CHANGELOG.md");

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    Heading,
    Point,
}
/// A line keeps its inline Markdown, such as **bold** and `code`.
#[derive(Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
}
/// `at`: when it was published, in seconds. The built-in notes don't know.
#[derive(Debug, PartialEq)]
pub struct Version {
    pub number: String,
    pub at: Option<i64>,
    pub lines: Vec<Line>,
}

fn line(l: &str) -> Line {
    let l = l.trim();
    let of = |kind, t: &str| Line {
        kind,
        text: t.trim().into(),
    };
    if l.starts_with('#') {
        return of(Kind::Heading, l.trim_start_matches('#'));
    }
    if let Some(p) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
        return of(Kind::Point, p);
    }
    match l.strip_prefix("**").and_then(|h| h.strip_suffix("**")) {
        Some(h) if !h.contains("**") => of(Kind::Heading, h),
        _ => of(Kind::Text, l),
    }
}
fn lines(notes: &str) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    let mut open = false;
    for l in notes.lines() {
        if l.trim().is_empty() {
            open = false;
            continue;
        }
        let new = line(l);
        // A sentence may be broken over several lines.
        if let Some(last) = out.last_mut().filter(|_| open && new.kind == Kind::Text) {
            last.text.push(' ');
            last.text += &new.text;
            continue;
        }
        open = new.kind != Kind::Heading;
        out.push(new);
    }
    out
}

/// The notes this copy of Vitrine was built with.
pub fn built_in() -> Vec<Version> {
    format!("\n{BUILT_IN}")
        .replace('\r', "")
        .split("\n## ")
        .skip(1)
        .filter_map(|s| {
            let (n, notes) = s.split_once('\n')?;
            Some(Version {
                number: n.trim().into(),
                at: None,
                lines: lines(notes),
            })
        })
        .collect()
}
/// The first releases only got a list of pull requests from GitHub. The built-in notes say more about those.
fn bare(notes: &str) -> bool {
    let n = notes.trim_start();
    n.is_empty() || n.starts_with("## What's Changed")
}

/// The privacy policy, without its title.
pub fn privacy() -> Vec<Line> {
    lines(include_str!("../../PRIVACY.md"))
        .into_iter()
        .skip(1)
        .collect()
}

fn read(list: &Value) -> Result<Vec<Version>> {
    let mut own = built_in();
    let list = list
        .as_array()
        .context("GitHub's answer wasn't a list of releases")?;
    Ok(list
        .iter()
        .filter(|r| {
            !["draft", "prerelease"]
                .iter()
                .any(|k| r[*k].as_bool().unwrap_or(false))
        })
        .filter_map(|r| {
            let number = r["tag_name"].as_str()?.trim_start_matches('v').to_string();
            let notes = r["body"].as_str().unwrap_or("");
            let at = r["published_at"]
                .as_str()
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                .map(jiff::Timestamp::as_second);
            let kept = own
                .iter()
                .position(|v| v.number == number)
                .filter(|_| bare(notes))
                .map(|i| own.swap_remove(i).lines);
            Some(Version {
                number,
                at,
                lines: kept.unwrap_or_else(|| lines(notes)),
            })
        })
        .collect())
}
/// Newest first, as GitHub lists them.
pub fn online() -> Result<Vec<Version>> {
    read(&crate::system::update::releases()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn notes_become_lines() {
        let l = lines(
            "**New**\r\n- **Drives.** Every drive\r\n  is a cabinet.\r\n- `[` slows\r\n\r\n**Two** words\r\n## Fixed\r\n* One",
        );
        let v: Vec<_> = l.iter().map(|l| (l.kind, l.text.as_str())).collect();
        assert_eq!(
            v,
            [
                (Kind::Heading, "New"),
                (Kind::Point, "**Drives.** Every drive is a cabinet."),
                (Kind::Point, "`[` slows"),
                (Kind::Text, "**Two** words"),
                (Kind::Heading, "Fixed"),
                (Kind::Point, "One")
            ]
        );
    }
    #[test]
    fn this_version_has_notes() {
        let v = built_in();
        assert_eq!(v[0].number, env!("CARGO_PKG_VERSION"));
        assert_eq!(v.last().unwrap().number, "1.0.0");
        assert!(v.iter().all(|v| !v.lines.is_empty()));
    }
    #[test]
    fn the_policy_is_whole() {
        let p = privacy();
        assert_eq!(p[0].kind, Kind::Text);
        assert!(
            p.iter().filter(|l| l.kind == Kind::Heading).count() == 4
                && p.iter()
                    .all(|l| !l.text.contains("](") || l.text.contains("](https://"))
        );
    }
    #[test]
    fn releases_are_read() {
        let v = read(&json!([{"tag_name": "v99.0.0", "draft": true, "body": "x"}, {"tag_name": "v98.0.0", "published_at": "1970-01-02T00:00:00Z", "body": "**Fixed**\n- It"}, {"tag_name": "v1.0.5", "body": "## What's Changed\n* A pull request"}, {"tag_name": "v0.0.1", "body": "## What's Changed\n* Another"}])).unwrap();
        assert_eq!(
            v.iter().map(|v| v.number.as_str()).collect::<Vec<_>>(),
            ["98.0.0", "1.0.5", "0.0.1"]
        );
        assert_eq!((v[0].at, v[0].lines.len()), (Some(86400), 2));
        assert!(v[1].lines.iter().any(|l| l.text.contains("Right-click")));
        assert_eq!(v[2].lines[1].text, "Another");
        assert!(read(&json!({"message": "rate limit"})).is_err());
    }
}
