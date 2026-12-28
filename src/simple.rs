// Names follow the Linux keymap. The other columns are HID page 7 and Set 1.
use std::io;

const KEYS: &[(&str, u16, u16)] = &[
    ("esc", 41, 1),
    ("backspace", 42, 14),
    ("tab", 43, 15),
    ("enter", 40, 28),
    ("space", 44, 57),
    ("capslock", 57, 58),
    ("grave", 53, 41),
    ("minus", 45, 12),
    ("equal", 46, 13),
    ("leftbrace", 47, 26),
    ("rightbrace", 48, 27),
    ("backslash", 49, 43),
    ("semicolon", 51, 39),
    ("apostrophe", 52, 40),
    ("comma", 54, 51),
    ("dot", 55, 52),
    ("slash", 56, 53),
    ("leftcontrol", 224, 29),
    ("rightcontrol", 228, 0xe01d),
    ("leftshift", 225, 42),
    ("rightshift", 229, 54),
    ("leftalt", 226, 56),
    ("rightalt", 230, 0xe038),
    ("leftmeta", 227, 0xe05b),
    ("rightmeta", 231, 0xe05c),
    ("left", 80, 0xe04b),
    ("right", 79, 0xe04d),
    ("up", 82, 0xe048),
    ("down", 81, 0xe050),
    ("home", 74, 0xe047),
    ("end", 77, 0xe04f),
    ("pageup", 75, 0xe049),
    ("pagedown", 78, 0xe051),
    ("delete", 76, 0xe053),
    ("insert", 73, 0xe052),
];

fn code(key: &str) -> Option<u16> {
    let (hid, scan) = match key.as_bytes() {
        [b'a'..=b'z'] => {
            let i = (key.as_bytes()[0] - b'a') as usize;
            (
                4 + i as u16,
                [
                    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20,
                    22, 47, 17, 45, 21, 44,
                ][i],
            )
        }
        [digit @ b'0'..=b'9'] => {
            let i = ((digit - b'0' + 9) % 10) as u16;
            (30 + i, 2 + i)
        }
        [b'f', b'1'..=b'9'] | [b'f', b'1', b'0'..=b'2'] => {
            let n = key[1..].parse::<u16>().ok()?;
            (57 + n, if n <= 10 { 58 + n } else { 76 + n })
        }
        _ => {
            let &(_, hid, scan) = KEYS.iter().find(|(name, _, _)| *name == key)?;
            (hid, scan)
        }
    };
    Some(if cfg!(windows) { scan } else { hid })
}

pub fn parse(text: &str) -> io::Result<Vec<(u16, u16)>> {
    let mut pairs = Vec::new();
    let mut section = "";
    let mut wildcard = false;
    for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        let error = || {
            io::Error::other(format!(
                "line {}: expected [ids] with *, or a simple [main] mapping",
                i + 1
            ))
        };
        match line {
            "" => continue,
            s if s.starts_with('#') => continue,
            "[ids]" if section.is_empty() => section = line,
            "*" if section == "[ids]" && !wildcard => wildcard = true,
            "[main]" if section.is_empty() || (section == "[ids]" && wildcard) => section = line,
            _ if section == "[main]" => {
                let (from, to) = line.split_once('=').ok_or_else(error)?;
                let from = code(from.trim()).ok_or_else(error)?;
                let to = code(to.trim()).ok_or_else(error)?;
                if pairs.iter().any(|&(key, _)| key == from) {
                    return Err(io::Error::other(format!(
                        "line {}: duplicate source",
                        i + 1
                    )));
                }
                pairs.push((from, to));
            }
            _ => return Err(error()),
        }
    }
    if pairs.is_empty() {
        return Err(io::Error::other("no key bindings"));
    }
    pairs.sort_unstable();
    Ok(pairs)
}

#[test]
fn simple_map_rejects_unsupported_layers_and_duplicate_keys() {
    let swap = parse(include_str!("../examples/swap.conf")).unwrap();
    if cfg!(windows) {
        assert_eq!(swap, [(1, 58), (58, 1)]);
    } else {
        assert_eq!(swap, [(41, 57), (57, 41)]);
    }
    for invalid in [
        "[main]\na=b\na=c",
        "[main]\na=macro(hello)",
        "[ids]\n1234:1234\n[main]\na=b",
        "[main]\nx=y\n[nav]\na=b",
    ] {
        assert!(parse(invalid).is_err());
    }
}
