use std::{collections::BTreeMap, fmt::Write, io, process::Command};

const KEYBOARD_PAGE: u64 = 7 << 32;
const SRC: &str = "HIDKeyboardModifierMappingSrc";
const DST: &str = "HIDKeyboardModifierMappingDst";
type Mapping = Vec<(u64, u64)>;

fn keyboard_properties() -> io::Result<String> {
    // The global property can differ from the mappings on individual keyboards.
    let output = Command::new("/usr/bin/hidutil")
        .args([
            "property",
            "--matching",
            r#"{"PrimaryUsagePage":1,"PrimaryUsage":6}"#,
            "--get",
            "UserKeyMapping",
        ])
        .output()?;
    if !output.status.success() {
        let detail = if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        };
        return Err(io::Error::other(format!(
            "hidutil --get failed ({}): {}",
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
    let output = keyboard_properties()?;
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

type Ref = *const std::ffi::c_void;
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDEventSystemClientCreateSimpleClient(allocator: Ref) -> Ref;
    fn IOHIDEventSystemClientCopyServices(client: Ref) -> Ref;
    fn IOHIDServiceClientGetRegistryID(service: Ref) -> Ref;
    fn IOHIDServiceClientSetProperty(service: Ref, key: Ref, value: Ref) -> u8;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Ref);
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: Ref, kind: isize, value: *mut i64) -> u8;
    fn CFStringCreateWithCString(
        allocator: Ref,
        text: *const std::ffi::c_char,
        encoding: u32,
    ) -> Ref;
    fn CFDataCreate(allocator: Ref, data: *const u8, size: isize) -> Ref;
    fn CFPropertyListCreateWithData(
        allocator: Ref,
        data: Ref,
        options: usize,
        format: *mut isize,
        error: *mut Ref,
    ) -> Ref;
}

struct Owned(Ref);
impl Owned {
    unsafe fn new(value: Ref) -> io::Result<Self> {
        if value.is_null() {
            return Err(io::Error::other("could not prepare keyboard mapping"));
        }
        Ok(Self(value))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: Each non-null Create or Copy result has one owner.
        unsafe { CFRelease(self.0) }
    }
}

fn set(current: &mut BTreeMap<u64, Mapping>, requested: &Mapping) -> io::Result<()> {
    use std::ptr::{null, null_mut};
    // The plist wrapper takes 44 bytes and each page 7 pair takes 153.
    let mut xml = String::with_capacity(44 + requested.len() * 153);
    xml.push_str(r#"<plist version="1.0"><array>"#);
    for (src, dst) in requested {
        write!(xml, "<dict><key>{SRC}</key><integer>{src}</integer><key>{DST}</key><integer>{dst}</integer></dict>").unwrap();
    }
    xml.push_str("</array></plist>");
    debug_assert_eq!(xml.len(), 44 + requested.len() * 153);
    let changed = || io::Error::other("keyboards or mappings changed before write");

    // SAFETY: The client and copied array keep all borrowed service references alive.
    // Only numeric IDs from the original keyboard snapshot can become write targets.
    unsafe {
        let client = Owned::new(IOHIDEventSystemClientCreateSimpleClient(null()))?;
        let services = Owned::new(IOHIDEventSystemClientCopyServices(client.0))?;
        let mut targets = BTreeMap::new();
        for i in 0..CFArrayGetCount(services.0) {
            let service = CFArrayGetValueAtIndex(services.0, i);
            let number = IOHIDServiceClientGetRegistryID(service);
            let mut id = 0;
            if number.is_null()
                || CFGetTypeID(number) != CFNumberGetTypeID()
                || CFNumberGetValue(number, 4, &mut id) == 0
                || id == 0
            {
                continue;
            }
            let id = id as u64;
            if current.contains_key(&id) && targets.insert(id, service).is_some() {
                return Err(changed());
            }
        }
        if targets.len() != current.len() {
            return Err(changed());
        }
        let key = Owned::new(CFStringCreateWithCString(
            null(),
            c"UserKeyMapping".as_ptr(),
            0x08000100,
        ))?;
        let data = Owned::new(CFDataCreate(null(), xml.as_ptr(), xml.len() as isize))?;
        let value = Owned::new(CFPropertyListCreateWithData(
            null(),
            data.0,
            0,
            null_mut(),
            null_mut(),
        ))?;
        for (id, service) in targets {
            if current[&id] == *requested {
                continue;
            }
            // Recheck before each write. IOKit has no atomic compare and set here.
            if read()? != *current {
                return Err(changed());
            }
            if IOHIDServiceClientSetProperty(service, key.0, value.0) == 0 {
                return Err(io::Error::other("could not set UserKeyMapping"));
            }
            current.insert(id, requested.clone());
        }
    }
    Ok(())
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

    let mut current = read()?;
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
    set(&mut current, &requested)?;
    if read()? != current {
        return Err(io::Error::other(
            "hidutil did not confirm UserKeyMapping on every keyboard",
        ));
    }
    Ok(())
}
