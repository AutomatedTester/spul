//! How Windows spells paths and the names of variables: in any case, with
//! `\` or `/`, and with a drive.

use std::{
    borrow::Cow,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// What a whole path in a test starts with.
#[cfg(test)]
pub(super) const DRIVE: &str = "C:";

/// Whether two variables are one: Windows does not look at the case of
/// their names, and calls its list of programs `Path`.
pub(super) fn same_name(a: &OsStr, b: &OsStr) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `path` as others spell it. Windows answers with `\\?\C:\x` when asked
/// where a path really is, which no variable has and many tools refuse.
pub(super) fn plain(path: &Path) -> PathBuf {
    if let Some(long) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        return match long.strip_prefix(r"UNC\") {
            Some(host) => format!(r"\\{host}").into(),
            None => long.into(),
        };
    }
    path.to_path_buf()
}

/// Whether `path` is one on the current drive, as `\x` is.
pub(super) fn on_this_drive(path: &str) -> bool {
    path.starts_with('\\') && !path.starts_with(r"\\")
}

/// How long the drive that `text` starts with is, as in `C:\x`, with any
/// slashes before it, as in `///C:/x`; 0 if there is none.
pub(super) fn drive_at(text: &str) -> usize {
    let slashes = text.len() - text.trim_start_matches('/').len();
    match text.as_bytes()[slashes..] {
        [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic() => slashes + "C:".len(),
        _ => 0,
    }
}

/// `path` with `separator` between its names.
pub(super) fn spelled<'a>(path: &'a str, separator: &str) -> Cow<'a, str> {
    path.replace('\\', "/").replace('/', separator).into()
}

pub(super) fn is_program(path: &Path) -> bool {
    let runs = |e: &OsStr| {
        ["exe", "cmd", "bat", "com"]
            .iter()
            .any(|r| e.eq_ignore_ascii_case(r))
    };
    path.is_file() && path.extension().is_some_and(runs)
}

/// `c`, which starts a path, in both ways it may be spelled.
pub(super) fn either_of(c: char) -> [char; 2] {
    match c {
        '/' | '\\' => ['/', '\\'],
        _ => [c.to_ascii_lowercase(), c.to_ascii_uppercase()],
    }
}

/// What follows the path `place` in `text`, which starts with it, whatever the
/// case and the separators, and what is between its names there.
pub(super) fn after_place<'a>(text: &'a str, place: &str) -> Option<(&'a str, &'static str)> {
    if let [_, b':'] | [_, b':', b'/' | b'\\'] = place.as_bytes() {
        // A whole drive, whose separator is that of what follows. With none
        // it is one only at the end: `d: 1` is no path.
        let drive = text.get(..2)?;
        let rest = &text[2..];
        let is_path = rest.is_empty() || rest.starts_with(['/', '\\']);
        let separator = if rest.starts_with(r"\\") {
            r"\\"
        } else if rest.starts_with('/') {
            "/"
        } else {
            r"\"
        };
        return (is_path && drive.eq_ignore_ascii_case(&place[..2])).then_some((rest, separator));
    }
    // As it is, and in quotes, where each `\` is two.
    let after = |quoted: bool| {
        let mut rest = text;
        for c in place.chars() {
            let t = rest.chars().next()?;
            if !matches!(c, '/' | '\\') {
                if !c.to_lowercase().eq(t.to_lowercase()) {
                    return None;
                }
                rest = &rest[t.len_utf8()..];
            } else if quoted {
                rest = rest.strip_prefix(r"\\")?;
            } else {
                rest = rest.strip_prefix(['/', '\\'])?;
            }
        }
        Some(rest)
    };
    if let Some(rest) = after(true) {
        return Some((rest, r"\\"));
    }
    let separator = if text[..text.len() - after(false)?.len()].contains('/') {
        "/"
    } else {
        r"\"
    };
    Some((after(false)?, separator))
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::super::*;

    #[test]
    fn a_path_is_led_however_windows_spells_it() {
        let dir = tempfile::tempdir().unwrap();
        let (root, copy) = (dir.path().join("My App"), dir.path().join("Copy"));
        for d in ["My App/tools", "My App/target", "Copy/tools"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let link = dir.path().join("link");
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &root])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let lead = Lead::new(&root, &copy, &[]);
        let led = |name: &str, text: &str| {
            let led = lead.value(OsStr::new(name), OsStr::new(text));
            led.into_string().unwrap()
        };
        let ways: [fn(&str) -> String; 3] = [
            |path| path.to_owned(),
            |path| path.replace('\\', "/"),
            |path| path.replace('\\', "\\\\"),
        ];
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        for way in ways {
            let (root, copy, link) = (way(&text(&root)), way(&text(&copy)), way(&text(&link)));
            let sep = &way("\\");
            for from in [&root, &root.to_uppercase(), &root.to_lowercase(), &link] {
                let said = format!("{from}{sep}new{sep}a.txt;{from}");
                let wanted = format!("{copy}{sep}new{sep}a.txt;{copy}");
                assert_eq!(led("OUT", &said), wanted);
            }
            let other = format!("{root}-2{sep}a.txt");
            assert_eq!(led("OUT", &other), other);
        }
        assert_eq!(
            led("CL", &format!("/nologo /Fo{}\\obj", text(&root))),
            format!("/nologo /Fo{}\\obj", text(&copy))
        );
        let url = |path: &Path| format!("file:///{}", text(path).replace('\\', "/"));
        for from in [&root, &link] {
            assert_eq!(led("OUT", &url(from)), url(&copy));
        }
        // What Windows calls its list of programs, with one not copied.
        let list = format!(
            "{};{}",
            text(&root.join("target")),
            text(&root).to_lowercase() + "/TOOLS"
        );
        let wanted = format!(
            "{};{}",
            text(&root.join("target")),
            text(&copy.join("tools"))
        );
        assert_eq!(led("Path", &list), wanted);
    }

    /// As a path is once Windows was asked where it really is.
    #[test]
    fn a_long_path_leads_and_is_led_as_a_plain_one() {
        let places = [(r"\\?\C:\lib".into(), r"\\?\C:\copy\lib".into())];
        let lead = Lead::new(
            Path::new(r"\\?\C:\app"),
            Path::new(r"\\?\C:\copy\app"),
            &places,
        );
        for (value, led) in [
            (
                r"file:C:/app/a.db?mode=rw",
                r"file:C:/copy/app/a.db?mode=rw",
            ),
            (r"file:///C:/app/x", r"file:///C:/copy/app/x"),
            (r"C:\lib\out", r"C:\copy\lib\out"),
            (r"\\?\C:\app\new", r"\\?\C:\copy\app\new"),
        ] {
            assert_eq!(lead.value(OsStr::new("OUT"), OsStr::new(value)), led);
        }
    }

    #[test]
    fn a_path_on_another_machine_is_led_however_it_is_spelled() {
        let places = [(r"\\host\share\app".into(), r"\\host\share\copy".into())];
        for (text, led) in [
            (r"\\host\share\app\x", r"\\host\share\copy\x"),
            (r"//HOST/share/app/x", r"//host/share/copy/x"),
            (r"\\\\host\\share\\app", r"\\\\host\\share\\copy"),
            (r"\\host\share\app-2", r"\\host\share\app-2"),
        ] {
            assert_eq!(moved(text, &places), led);
        }
    }

    #[test]
    fn a_whole_drive_is_led_like_any_directory() {
        for drive in [r"D:\", "D:"] {
            let places = [(drive.into(), r"C:\copy\D".into())];
            for (text, led) in [
                (r"d:\src", r"C:\copy\D\src"),
                ("D:/src", "C:/copy/D/src"),
                (r"D:\\src", r"C:\\copy\\D\\src"),
                (r"D:\", r"C:\copy\D\"),
                ("d: 1", "d: 1"),
                ("D:", r"C:\copy\D"),
            ] {
                assert_eq!(moved(text, &places), led);
            }
        }
    }

    /// Windows has one variable, whatever the case of its name.
    #[test]
    fn what_a_command_is_given_wins_over_what_it_inherits_in_another_case() {
        let root = std::env::var("USERPROFILE").unwrap();
        let lead = Lead::new(Path::new(&root), Path::new("C:\\copy"), &[]);
        let mut cmd = Command::new("true");
        cmd.env("UserProfile", "D:\\mine");
        lead.apply(&mut cmd);
        let of = |cmd: &Command| {
            let mut all = cmd.get_envs();
            let is = |name: &OsStr| name.eq_ignore_ascii_case("userprofile");
            all.find(|(n, _)| is(n)).unwrap().1.unwrap().to_owned()
        };
        assert_eq!(of(&cmd), "D:\\mine");
    }
}
