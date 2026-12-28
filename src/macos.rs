use std::{collections::BTreeMap, fmt::Write, io, process::Command};

const KEYBOARD_PAGE: u64 = 7 << 32;
const SRC: &str = "HIDKeyboardModifierMappingSrc";
const DST: &str = "HIDKeyboardModifierMappingDst";
type Mapping = Vec<(u64, u64)>;

fn property(action: &str, value: &str) -> io::Result<String> {
    // The global property can differ from the mappings on individual keyboards.
    let output = Command::new("/usr/bin/hidutil")
        .args([
            "property",
            "--matching",
            r#"{"PrimaryUsagePage":1,"PrimaryUsage":6}"#,
            action,
            value,
        ])
        .output()?;
    if !output.status.success() {
        let detail = if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        };
        return Err(io::Error::other(format!(
            "hidutil {action} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(detail).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

// hidutil prints an array of dictionaries with decimal usage values.
fn parse_mapping(body: &str) -> Option<Mapping> {
    let mut pairs = Vec::new();
    if body.is_empty() || body == "null" {
        return Some(pairs);
    }
    for entry in body.split(',') {
        let fields = entry
            .trim()
            .strip_prefix('{')?
            .strip_suffix('}')?
            .trim()
            .strip_suffix(';')?;
        let mut src = None;
        let mut dst = None;
        for field in fields.split(';') {
            let (key, value) = field.split_once('=')?;
            let value = value.trim().parse().ok()?;
            match key.trim() {
                SRC if src.is_none() => src = Some(value),
                DST if dst.is_none() => dst = Some(value),
                _ => return None,
            }
        }
        pairs.push((src?, dst?));
    }
    pairs.sort_unstable();
    Some(pairs)
}

fn parse_keyboards(output: &str) -> Option<BTreeMap<u64, Mapping>> {
    if let Some(array) = output.strip_prefix('(') {
        let mapping = parse_mapping(array.strip_suffix(')')?.trim())?;
        return Some(BTreeMap::from([(0, mapping)]));
    }
    let (header, data) = output.split_once('\n').unwrap_or((output, ""));
    if !header.split_whitespace().eq(["RegistryID", "Key", "Value"]) {
        return None;
    }
    let mut keyboards = BTreeMap::new();
    let mut rows = data.trim();
    while !rows.is_empty() {
        let (prefix, rest) = rows.split_once('(')?;
        let mut columns = prefix.split_whitespace();
        let id = columns.next()?;
        let id = u64::from_str_radix(id.strip_prefix("0x").unwrap_or(id), 16).ok()?;
        if !columns.eq(["UserKeyMapping"]) {
            return None;
        }
        let (body, rest) = rest.split_once(')')?;
        if keyboards.insert(id, parse_mapping(body.trim())?).is_some() {
            return None;
        }
        rows = rest.trim();
    }
    Some(keyboards)
}

fn read() -> io::Result<BTreeMap<u64, Mapping>> {
    let output = property("--get", "UserKeyMapping")?;
    let keyboards = parse_keyboards(output.trim()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "unrecognized hidutil UserKeyMapping output",
        )
    })?;
    if keyboards.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "hidutil found no keyboards",
        ));
    }
    Ok(keyboards)
}

pub fn apply(pairs: &[(u16, u16)], remove: bool) -> io::Result<()> {
    let usage = |key: u16| KEYBOARD_PAGE | u64::from(key);
    let mut requested: Mapping = pairs
        .iter()
        .map(|&(src, dst)| (usage(src), usage(dst)))
        .collect();
    requested.sort_unstable();
    if requested.is_empty() || requested.windows(2).any(|p| p[0].0 == p[1].0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a nonempty mapping with unique source keys",
        ));
    }

    let current = read()?;
    if current
        .values()
        .any(|map| !map.is_empty() && *map != requested)
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "refusing to replace a different UserKeyMapping",
        ));
    }
    if remove {
        requested.clear();
    }
    if current.values().all(|map| *map == requested) {
        return Ok(());
    }
    if remove {
        property("--set", r#"{"UserKeyMapping":[]}"#)?;
    } else {
        // The wrapper takes 21 bytes. Each page 7 pair takes 90 including a comma.
        let mut payload = String::with_capacity(21 + requested.len() * 90);
        payload.push_str(r#"{"UserKeyMapping":["#);
        for (index, (src, dst)) in requested.iter().enumerate() {
            if index != 0 {
                payload.push(',');
            }
            write!(payload, r#"{{"{SRC}":{src},"{DST}":{dst}}}"#).unwrap();
        }
        payload.push_str("]}");
        property("--set", &payload)?;
    }
    let actual = read()?;
    if !actual.keys().eq(current.keys()) || actual.values().any(|map| *map != requested) {
        return Err(io::Error::other(
            "hidutil did not confirm UserKeyMapping on every keyboard",
        ));
    }
    Ok(())
}
