//! Keeps assets/third-party.txt, the list shown in Settings, in step with what is really built in.
//! After changing dependencies: `$env:UPDATE_LICENCES=1; cargo test --test licences`
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

const HEAD: &str = "Vitrine is made with the work below. Each part keeps its own licence, given in full.\nWhere a part offers a choice of licences, Vitrine uses it under the MIT licence if that is one of them.\nmpv and FFmpeg are separate programs and are not included in Vitrine.\n";
/// Parts whose package leaves its licence text out: (start of the name, file in assets/licences).
const ELSEWHERE: &[(&str, &str)] = &[
    ("clipboard-win", "clipboard-win"),
    ("lyon_", "lyon"),
    ("profiling", "profiling"),
    ("skia-", "rust-skia"),
    ("spirv", "rspirv"),
    ("taffy", "taffy"),
];

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn text(p: &Path) -> String {
    let t = String::from_utf8_lossy(
        &std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())),
    )
    .replace("\r\n", "\n");
    t.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .to_string()
}

/// Everything linked into the program. Build tools and macros run on the developer's PC only.
fn shipped(m: &Value) -> Vec<&Value> {
    let pkgs: HashMap<&str, &Value> = m["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (s(p, "id"), p))
        .collect();
    let nodes: HashMap<&str, &Value> = m["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (s(n, "id"), n))
        .collect();
    let root = s(&m["resolve"], "root");
    let (mut seen, mut todo) = (BTreeSet::new(), vec![root]);
    while let Some(id) = todo.pop() {
        let mac = pkgs[id]["targets"].as_array().unwrap().iter().any(|t| {
            t["kind"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == "proc-macro")
        });
        if mac || !seen.insert(id) {
            continue;
        }
        todo.extend(
            nodes[id]["deps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| {
                    d["dep_kinds"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|k| k["kind"].is_null())
                })
                .map(|d| s(d, "pkg")),
        );
    }
    let mut v: Vec<_> = seen
        .into_iter()
        .filter(|i| *i != root)
        .map(|i| pkgs[i])
        .collect();
    v.sort_by_key(|p| (s(p, "name"), s(p, "version")));
    v
}

fn licence_text(p: &Value, own: &Path) -> String {
    let (name, terms) = (s(p, "name"), s(p, "license"));
    if terms.contains("LicenseRef-Slint-Royalty-free-2.0") {
        return text(&own.join("slint.txt"));
    }
    let dir = Path::new(s(p, "manifest_path")).parent().unwrap();
    let list = |d: &Path| {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
            .collect::<Vec<_>>()
    };
    let mut files = list(dir);
    files.retain(|f| {
        let n = f.0.to_lowercase();
        ["licen", "copying", "notice", "unlicense", "copyright"]
            .iter()
            .any(|x| n.starts_with(x))
    });
    if files.is_empty() {
        files = list(&dir.join("LICENSES"));
    }
    files.sort();
    let is = |n: &str, w: &str| n.to_lowercase().contains(w);
    let choice = (terms.contains(" OR ") || terms.contains('/')) && !terms.contains(" AND ");
    if choice && terms.contains("MIT") && files.iter().any(|f| is(&f.0, "mit")) {
        files.retain(|f| is(&f.0, "mit") || is(&f.0, "notice") || is(&f.0, "copyright"));
    }
    if files.is_empty() {
        let f = ELSEWHERE.iter().find(|x| name.starts_with(x.0)).unwrap_or_else(|| panic!("{name} ({terms}) has no licence file. Put its text in assets/licences and add it to ELSEWHERE."));
        return text(&own.join(format!("{}.txt", f.1)));
    }
    files
        .iter()
        .map(|f| text(&f.1))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[test]
fn third_party_list_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let own = root.join("assets/licences");
    let o = std::process::Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            "x86_64-pc-windows-msvc",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let m: Value = serde_json::from_slice(&o.stdout).unwrap();
    let parts = shipped(&m);
    let mut out = String::from(HEAD);
    let mut add = |names: &str, body: &str| {
        out += &format!("\n{}\n{names}\n\n{body}\n", "=".repeat(80));
    };

    let mut inside: Vec<_> = std::fs::read_dir(&own)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("bundled-")
        })
        .collect();
    inside.sort();
    for f in inside {
        let t = text(&f);
        let (head, body) = t.split_once('\n').unwrap();
        let h: Vec<_> = head.split('|').map(str::trim).collect();
        // These were read from the source of one exact version, so a newer one has to be looked at again.
        if !h[3].is_empty() {
            assert!(
                parts
                    .iter()
                    .any(|p| format!("{} {}", s(p, "name"), s(p, "version")) == h[3]),
                "{} was checked for {}, which has changed. Compare its licence, then correct the first line.",
                f.display(),
                h[3]
            );
        }
        add(
            &format!("{}\n{}\n{}", h[0], h[1], h[2]),
            body.trim_matches('\n'),
        );
    }
    let mut same: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &parts {
        same.entry(licence_text(p, &own)).or_default().push(
            format!(
                "{} {}  ({})  {}",
                s(p, "name"),
                s(p, "version"),
                s(p, "license"),
                s(p, "repository")
            )
            .trim_end()
            .to_string(),
        );
    }
    let mut same: Vec<_> = same.into_iter().map(|(t, n)| (n, t)).collect();
    same.sort();
    for (n, t) in same {
        add(&n.join("\n"), &t);
    }

    let file = root.join("assets/third-party.txt");
    if std::env::var_os("UPDATE_LICENCES").is_some() {
        std::fs::write(&file, &out).unwrap();
    }
    let have = std::fs::read_to_string(&file)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        have == out,
        "assets/third-party.txt is out of date. Run: $env:UPDATE_LICENCES=1; cargo test --test licences"
    );
}
