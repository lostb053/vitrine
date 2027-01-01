//! What the info strip opens into: every track of a title, and where its files are.
use crate::PathLine;
use crate::Spec;
use crate::SpecLine;
use crate::library::db::MediaFile;
use crate::player;
use crate::ui;
use serde_json::Value;
use slint::{ModelRc, SharedString, VecModel};

const LANGS: &[(&str, &str)] = &[
    ("eng en", "English"),
    ("jpn ja", "Japanese"),
    ("hin hi", "Hindi"),
    ("spa es", "Spanish"),
    ("fre fra fr", "French"),
    ("ger deu de", "German"),
    ("ita it", "Italian"),
    ("por pt", "Portuguese"),
    ("rus ru", "Russian"),
    ("chi zho zh", "Chinese"),
    ("kor ko", "Korean"),
    ("ara ar", "Arabic"),
    ("tam ta", "Tamil"),
    ("tel te", "Telugu"),
    ("mal ml", "Malayalam"),
    ("kan kn", "Kannada"),
    ("mar mr", "Marathi"),
    ("ben bn", "Bengali"),
    ("pan pa", "Punjabi"),
    ("guj gu", "Gujarati"),
    ("urd ur", "Urdu"),
    ("dut nld nl", "Dutch"),
    ("swe sv", "Swedish"),
    ("nor nob no nb", "Norwegian"),
    ("dan da", "Danish"),
    ("fin fi", "Finnish"),
    ("ice isl is", "Icelandic"),
    ("pol pl", "Polish"),
    ("cze ces cs", "Czech"),
    ("slo slk sk", "Slovak"),
    ("slv sl", "Slovenian"),
    ("hun hu", "Hungarian"),
    ("rum ron ro", "Romanian"),
    ("bul bg", "Bulgarian"),
    ("gre ell el", "Greek"),
    ("tur tr", "Turkish"),
    ("heb he", "Hebrew"),
    ("tha th", "Thai"),
    ("vie vi", "Vietnamese"),
    ("ind id", "Indonesian"),
    ("may msa ms", "Malay"),
    ("fil tgl tl", "Filipino"),
    ("ukr uk", "Ukrainian"),
    ("hrv hr", "Croatian"),
    ("srp sr", "Serbian"),
    ("bos bs", "Bosnian"),
    ("mac mkd mk", "Macedonian"),
    ("alb sqi sq", "Albanian"),
    ("cat ca", "Catalan"),
    ("baq eus eu", "Basque"),
    ("glg gl", "Galician"),
    ("est et", "Estonian"),
    ("lav lv", "Latvian"),
    ("lit lt", "Lithuanian"),
    ("per fas fa", "Persian"),
    ("lat la", "Latin"),
    ("zxx", "No speech"),
];

fn lang(code: &str) -> String {
    if code.is_empty() || code == "und" {
        return "Unknown language".into();
    }
    let c = code.split('-').next().unwrap_or(code);
    LANGS
        .iter()
        .find(|l| l.0.split(' ').any(|x| x == c))
        .map_or_else(|| code.to_uppercase(), |l| l.1.into())
}
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn joined(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("  ·  ")
}

/// Distinct things in the order they first appear, with the number of files each is in.
#[derive(Default)]
struct Tally(Vec<(String, String, usize, usize)>);
impl Tally {
    fn add(&mut self, main: String, note: String, file: usize) {
        match self.0.iter_mut().find(|x| x.0 == main && x.1 == note) {
            Some(x) => {
                if x.3 != file {
                    x.2 += 1;
                    x.3 = file;
                }
            }
            None => self.0.push((main, note, 1, file)),
        }
    }
    /// Says how many files a line applies to, unless it is all of them.
    fn lines(self, files: usize) -> Vec<SpecLine> {
        self.0
            .into_iter()
            .map(|(main, note, n, _)| {
                let some = if n < files {
                    format!("in {n} of {files} files")
                } else {
                    String::default()
                };
                line(&main, &joined(&[&note, &some]))
            })
            .collect()
    }
}
fn line(main: &str, note: &str) -> SpecLine {
    SpecLine {
        main: main.into(),
        note: note.into(),
    }
}
fn spec(heading: &str, lines: Vec<SpecLine>) -> Spec {
    Spec {
        heading: heading.into(),
        tight: false,
        lines: ModelRc::new(VecModel::from(lines)),
    }
}

fn picture(v: &Value) -> (String, String) {
    let codec = match text(v, "codec") {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        c => c.to_uppercase(),
    };
    let fps = v["fps"]
        .as_f64()
        .filter(|f| *f > 0.0)
        .map_or_else(String::default, |f| format!("{f} fps"));
    let hdr = Some(text(v, "hdr"))
        .filter(|h| !h.is_empty())
        .unwrap_or("SDR");
    (
        format!("{} × {}", v["w"], v["h"]),
        joined(&[
            &codec,
            &format!("{}-bit", v["bits"].as_i64().unwrap_or(8)),
            hdr,
            &fps,
        ]),
    )
}
fn sound(a: &Value) -> String {
    let ch = text(a, "ch")
        .replace("(side)", "")
        .replace("stereo", "Stereo")
        .replace("mono", "Mono");
    let name = match (text(a, "codec"), text(a, "profile")) {
        ("eac3", p) if p.contains("Atmos") => "Dolby Digital Plus Atmos".into(),
        ("truehd", p) if p.contains("Atmos") => "TrueHD Atmos".into(),
        ("eac3", _) => "Dolby Digital Plus".into(),
        ("ac3", _) => "Dolby Digital".into(),
        _ => ui::codec(a),
    };
    format!("{name} {ch}").trim().to_string()
}
/// A track's own title, when it says more than its language does.
fn extra<'a>(a: &'a Value, lang: &str) -> &'a str {
    let t = text(a, "title");
    if t.eq_ignore_ascii_case(lang) { "" } else { t }
}
fn subtitle_kind(s: &Value) -> &'static str {
    let t = text(s, "title").to_lowercase();
    if t.contains("forced") {
        "forced"
    } else if t.contains("sdh") || t.contains("cc") {
        "for hard of hearing"
    } else if t.contains("sign") || t.contains("song") {
        "signs and songs"
    } else {
        ""
    }
}

pub fn specs(files: &[MediaFile]) -> Vec<Spec> {
    let read: Vec<(&MediaFile, Value)> = files
        .iter()
        .filter(|f| f.kind != "extra")
        .filter_map(|f| Some((f, serde_json::from_str(&f.info).ok()?)))
        .collect();
    let n = read.len();
    if n == 0 {
        return vec![spec(
            "Tracks",
            vec![line(
                "Not read yet",
                "They appear once this title has been scanned",
            )],
        )];
    }
    let (mut video, mut audio, mut kinds, mut subs) = (
        Tally::default(),
        Tally::default(),
        Tally::default(),
        Tally::default(),
    );
    let mut rate = 0;
    for (i, (f, v)) in read.iter().enumerate() {
        if !v["video"].is_null() {
            let (a, b) = picture(&v["video"]);
            video.add(a, b, i);
        }
        for a in v["audio"].as_array().into_iter().flatten() {
            let l = lang(text(a, "lang"));
            let own = if n == 1 { extra(a, &l) } else { "" };
            let s = sound(a);
            let note = if !own.is_empty() && own.contains(ui::codec(a).as_str()) {
                own.to_string()
            } else {
                joined(&[&s, own])
            };
            audio.add(l, note, i);
        }
        for s in v["subs"].as_array().into_iter().flatten() {
            subs.add(lang(text(s, "lang")), subtitle_kind(s).into(), i);
        }
        rate += v["rate"].as_i64().unwrap_or(0);
        let ext = std::path::Path::new(&f.rel)
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        kinds.add(
            if f.source.is_empty() {
                ext.clone()
            } else {
                f.source.clone()
            },
            if f.source.is_empty() {
                String::default()
            } else {
                ext
            },
            i,
        );
    }
    let mut picture = video.lines(n);
    if rate > 0 {
        picture.push(line(
            &format!("{:.1} Mbps", rate as f64 / n as f64 / 1e6),
            if n > 1 {
                "average bitrate"
            } else {
                "overall bitrate"
            },
        ));
    }
    picture.extend(kinds.lines(n));
    let mut out = vec![
        spec("Video", picture),
        spec("Audio", or_none(audio.lines(n))),
    ];
    let subs = or_none(languages(subs, n));
    let half = if subs.len() > 7 {
        subs.len().div_ceil(2)
    } else {
        subs.len()
    };
    out.push(Spec {
        tight: true,
        ..spec("Subtitles", subs[..half].to_vec())
    });
    if half < subs.len() {
        out.push(Spec {
            tight: true,
            ..spec("", subs[half..].to_vec())
        });
    }
    out
}
fn or_none(v: Vec<SpecLine>) -> Vec<SpecLine> {
    if v.is_empty() {
        vec![line("None", "")]
    } else {
        v
    }
}

/// One line per language, with its special versions in the note.
fn languages(t: Tally, files: usize) -> Vec<SpecLine> {
    let mut names: Vec<String> = t.0.iter().map(|x| x.0.clone()).collect();
    names.sort();
    names.dedup();
    names.sort_by_key(|l| l != "English");
    names
        .into_iter()
        .map(|l| {
            let of: Vec<_> = t.0.iter().filter(|x| x.0 == l).collect();
            let most = of.iter().map(|x| x.2).max().unwrap_or(0);
            let mut kinds: Vec<&str> = of.iter().map(|x| x.1.as_str()).collect();
            kinds.sort_unstable();
            if kinds.len() > 1 {
                if let Some(k) = kinds.first_mut().filter(|k| k.is_empty()) {
                    *k = "full";
                }
            }
            let some = if most < files {
                format!("{most} of {files}")
            } else {
                String::default()
            };
            let what = kinds
                .into_iter()
                .filter(|k| !k.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            line(&l, &joined(&[&what, &some]))
        })
        .collect()
}

/// Every file under the folder it is in.
pub fn paths(files: &[MediaFile]) -> Vec<PathLine> {
    let (mut out, mut last): (Vec<PathLine>, Option<std::path::PathBuf>) = (vec![], None);
    for f in files {
        let p = f.path();
        let dir = p.parent().map(std::path::Path::to_path_buf);
        if dir != last {
            let t: SharedString = dir
                .as_ref()
                .map(|d| d.display().to_string())
                .unwrap_or_default()
                .into();
            out.push(PathLine {
                head: true,
                text: t,
                ..PathLine::default()
            });
            last = dir;
        }
        out.push(PathLine {
            id: f.id as i32,
            head: false,
            code: if f.kind == "episode" {
                player::label(f)
            } else {
                String::default()
            }
            .into(),
            text: p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
                .into(),
            size: ui::size(f.size).into(),
            full: p.display().to_string().into(),
            offline: !f.online,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    fn file(id: i64, info: &str) -> MediaFile {
        MediaFile {
            id,
            root: "D:\\Shows".into(),
            rel: format!("Show\\Season 01\\Show - S01E0{id}.mkv"),
            kind: "episode".into(),
            season: Some(1),
            episode: Some(id as i32),
            info: info.into(),
            online: true,
            ..MediaFile::default()
        }
    }
    #[test]
    fn tracks_that_differ_say_so() {
        let one = r#"{"video":{"codec":"hevc","w":1920,"h":1080,"hdr":"","fps":23.976,"bits":10},"audio":[{"codec":"ac3","ch":"5.1(side)","lang":"eng"}],"subs":[{"lang":"ger","title":"German (Forced)"},{"lang":"ger","title":"German"},{"lang":"eng","title":""}],"rate":4000000}"#;
        let two = r#"{"video":{"codec":"hevc","w":1920,"h":1080,"hdr":"","fps":23.976,"bits":10},"audio":[{"codec":"ac3","ch":"5.1(side)","lang":"eng"},{"codec":"aac","ch":"stereo","lang":"jpn"}],"subs":[{"lang":"en","title":""}],"rate":6000000}"#;
        let s = specs(&[file(1, one), file(2, two)]);
        let all = |i: usize| {
            s[i].lines
                .iter()
                .map(|l| (l.main.to_string(), l.note.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            all(0)[..2],
            [
                (
                    "1920 × 1080".into(),
                    "HEVC  ·  10-bit  ·  SDR  ·  23.976 fps".into()
                ),
                ("5.0 Mbps".into(), "average bitrate".into())
            ]
        );
        assert_eq!(
            all(1),
            [
                ("English".into(), "Dolby Digital 5.1".into()),
                ("Japanese".into(), "AAC Stereo  ·  in 1 of 2 files".into())
            ]
        );
        assert_eq!(
            all(2),
            [
                ("English".into(), String::default()),
                ("German".into(), "full, forced  ·  1 of 2".into())
            ]
        );
    }
    #[test]
    fn files_sit_under_their_folder() {
        let p = paths(&[file(1, ""), file(2, "")]);
        assert_eq!(
            p.iter().map(|x| x.head).collect::<Vec<_>>(),
            [true, false, false]
        );
        assert_eq!(
            (p[0].text.as_str(), p[2].full.as_str()),
            (
                "D:\\Shows\\Show\\Season 01",
                "D:\\Shows\\Show\\Season 01\\Show - S01E02.mkv"
            )
        );
    }
}
