// Windows applies the machine-wide Scancode Map at boot.
use std::io;

fn encode(pairs: &[(u16, u16)]) -> io::Result<Vec<u8>> {
    let valid = |code| matches!(code, 1..=0xff | 0xe001..=0xe0ff);
    // Each nonzero byte can occur once as a source with and without E0.
    if pairs.is_empty() || pairs.len() > 2 * u8::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid map size",
        ));
    }
    let mut pairs = std::borrow::Cow::Borrowed(pairs);
    if !pairs.is_sorted() {
        pairs.to_mut().sort_unstable();
    }
    let mut data = Vec::with_capacity(16 + 4 * pairs.len());
    data.extend_from_slice(&[0; 8]);
    // The count includes the final null mapping.
    data.extend_from_slice(&(pairs.len() as u32 + 1).to_le_bytes());
    let mut previous = 0;
    for &(source, target) in pairs.iter() {
        if !valid(source) || source == previous || (target != 0 && !valid(target)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid or duplicate scan code",
            ));
        }
        data.extend_from_slice(&target.to_le_bytes());
        data.extend_from_slice(&source.to_le_bytes());
        previous = source;
    }
    data.extend_from_slice(&[0; 4]);
    Ok(data)
}

const REG_BINARY: u32 = 3;

fn needs_change(
    status: i32,
    kind: u32,
    current: &[u8],
    expected: &[u8],
    remove: bool,
) -> io::Result<bool> {
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_MORE_DATA: i32 = 234;
    match status {
        ERROR_FILE_NOT_FOUND => Ok(!remove),
        0 if kind == REG_BINARY && current == expected => Ok(remove),
        0 | ERROR_MORE_DATA => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a different Scancode Map already exists",
        )),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

#[cfg(windows)]
pub fn apply(pairs: &[(u16, u16)], remove: bool) -> io::Result<()> {
    use std::ffi::{c_char, c_void};
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    use std::ptr::null_mut;

    #[link(name = "ktmw32")]
    unsafe extern "system" {
        fn CreateTransaction(
            attributes: *mut c_void,
            id: *mut c_void,
            options: u32,
            isolation: u32,
            flags: u32,
            timeout: u32,
            description: *mut u16,
        ) -> RawHandle;
        fn CommitTransaction(transaction: RawHandle) -> i32;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyTransactedA(
            root: RawHandle,
            path: *const c_char,
            options: u32,
            access: u32,
            key: *mut RawHandle,
            transaction: RawHandle,
            reserved: *mut c_void,
        ) -> i32;
        fn RegQueryValueExA(
            key: RawHandle,
            name: *const c_char,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            size: *mut u32,
        ) -> i32;
        fn RegSetValueExA(
            key: RawHandle,
            name: *const c_char,
            reserved: u32,
            kind: u32,
            data: *const u8,
            size: u32,
        ) -> i32;
        fn RegDeleteValueA(key: RawHandle, name: *const c_char) -> i32;
        fn RegCloseKey(key: RawHandle) -> i32;
    }

    const HKLM: RawHandle = 0x80000002u32 as i32 as isize as RawHandle;
    const KEY_QUERY_VALUE: u32 = 1;
    const KEY_SET_VALUE: u32 = 2;
    let path = cr"SYSTEM\CurrentControlSet\Control\Keyboard Layout".as_ptr();
    let name = c"Scancode Map".as_ptr();
    let expected = encode(pairs)?;
    let mut current = vec![0; expected.len()];
    let mut size = current.len() as u32;
    let mut kind = 0;
    let mut key = null_mut();

    // SAFETY: Default transaction parameters. Closing an uncommitted transaction rolls it back.
    let transaction = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null_mut()) };
    if transaction == -1isize as RawHandle {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The new transaction handle is uniquely owned and closed with CloseHandle.
    let _owner = unsafe { OwnedHandle::from_raw_handle(transaction) };

    // SAFETY: Both names are static C strings. The key is used only after a successful
    // open and closed once. Buffer sizes match their allocations for each call.
    unsafe {
        let status = RegOpenKeyTransactedA(
            HKLM,
            path,
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut key,
            transaction,
            null_mut(),
        );
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status));
        }
        let status = RegQueryValueExA(
            key,
            name,
            null_mut(),
            &mut kind,
            current.as_mut_ptr(),
            &mut size,
        );
        current.truncate(size as usize);
        let change = needs_change(status, kind, &current, &expected, remove);
        let status = match change {
            Ok(true) if remove => RegDeleteValueA(key, name),
            Ok(true) => RegSetValueExA(
                key,
                name,
                0,
                REG_BINARY,
                expected.as_ptr(),
                expected.len() as u32,
            ),
            _ => 0,
        };
        let close = RegCloseKey(key);
        let change = change?;
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status));
        }
        if close != 0 {
            return Err(io::Error::from_raw_os_error(close));
        }
        if change && CommitTransaction(transaction) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[test]
fn encodes_extended_keys_and_disabled_targets() {
    assert_eq!(
        encode(&[(0xe038, 0xe020), (0xe01d, 0)]).unwrap(),
        *b"\0\0\0\0\0\0\0\0\x03\0\0\0\0\0\x1d\xe0\x20\xe0\x38\xe0\0\0\0\0"
    );
    assert!(encode(&[(1, 2), (1, 3)]).is_err());
}

#[test]
fn protects_existing_maps() {
    let map = encode(&[(0x3a, 1)]).unwrap();
    let other = encode(&[(1, 0x3a)]).unwrap();
    for remove in [false, true] {
        assert_eq!(needs_change(2, 0, &[], &map, remove).unwrap(), !remove);
        assert_eq!(
            needs_change(0, REG_BINARY, &map, &map, remove).unwrap(),
            remove
        );
        assert!(needs_change(0, 1, &map, &map, remove).is_err());
        assert!(needs_change(0, REG_BINARY, &other, &map, remove).is_err());
        assert!(needs_change(0, REG_BINARY, &map[..16], &map, remove).is_err());
        assert!(needs_change(234, REG_BINARY, &map, &map, remove).is_err());
    }
}
