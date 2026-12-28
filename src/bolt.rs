// Logi Bolt HID++ transport. Only the vendor interface carries control reports.
use keyd_rust::{
    keys::{KEYD_F9, KEYD_F16, KEYD_F17, KEYD_F18, KEYD_SYSRQ},
    linux, runtime, vkbd,
};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::fd::{AsFd, AsRawFd},
    os::unix::fs::OpenOptionsExt,
    time::{Duration, Instant},
};

type Report = [u8; 20];
const MX: u16 = 0xb369;
const M650: u16 = 0xb02a;
const DICTATION: u16 = 0x103;
const EMOJI: u16 = 0x108;
const SCREEN_CAPTURE: u16 = 0x10a;
const KEYS: [u16; 3] = [DICTATION, EMOJI, SCREEN_CAPTURE];
const FORWARD: u16 = 0x56;

struct Receiver {
    file: File,
    pending: std::collections::VecDeque<Report>,
    sequence: u8,
    cleaning_up: bool,
}

impl Receiver {
    fn open() -> io::Result<Self> {
        let mut found = None;
        for entry in fs::read_dir("/sys/class/hidraw")? {
            let entry = entry?;
            let path = entry.path().join("device");
            if !fs::read_to_string(path.join("uevent"))
                .unwrap_or_default()
                .lines()
                .any(|s| s == "HID_ID=0003:0000046D:0000C548")
                || fs::read_to_string(path.join("../bInterfaceNumber"))
                    .unwrap_or_default()
                    .trim()
                    != "02"
            {
                continue;
            }
            if found.is_some() {
                return Err(io::Error::other("connect one Bolt receiver at a time"));
            }
            found = Some(
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(linux::O_NONBLOCK as i32)
                    .open(std::path::Path::new("/dev").join(entry.file_name()))?,
            );
        }
        Ok(Self {
            file: found.ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "no compatible Logi Bolt receiver")
            })?,
            pending: Default::default(),
            sequence: 7,
            cleaning_up: false,
        })
    }

    fn wait_for_receiver() -> io::Result<Self> {
        match Self::open() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::wait_for_hotplug(),
            other => other,
        }
    }

    #[cold]
    fn wait_for_hotplug() -> io::Result<Self> {
        let watch = linux::inotify_create()?;
        linux::inotify_watch(watch.as_fd(), c"/dev")?;
        // Rescan after arming the watch in case the receiver arrived during setup.
        loop {
            match Self::open() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                other => return other,
            }
            let mut fds = [linux::PollFd {
                fd: watch.as_raw_fd(),
                events: linux::POLLIN,
                revents: 0,
            }];
            runtime::poll_interruptible(&mut fds, -1)?;
            linux::read(watch.as_fd(), &mut [0; 4096])?;
        }
    }

    fn receive(&mut self, until: Option<Instant>) -> io::Result<Report> {
        loop {
            let timeout = match until {
                None => -1,
                Some(t) => {
                    let left = t.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    left.as_millis() as i32 + 1
                }
            };
            let mut fds = [linux::PollFd {
                fd: self.file.as_raw_fd(),
                events: linux::POLLIN,
                revents: 0,
            }];
            // Only bounded cleanup requests may wait after a shutdown signal.
            let ready = if self.cleaning_up && until.is_some() {
                linux::poll(&mut fds, timeout)
            } else {
                runtime::poll_interruptible(&mut fds, timeout)
            }?;
            if ready == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if fds[0].revents & linux::POLLIN == 0 {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let mut r = [0; 20];
            match self.file.read(&mut r) {
                Ok(7) if r[0] == 0x10 => return Ok(r),
                Ok(20) if r[0] == 0x11 => return Ok(r),
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn request(&mut self, slot: u8, feature: u8, function: u8, data: &[u8]) -> io::Result<Report> {
        if !self.cleaning_up && runtime::shutdown_signal() != 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let result = self.exchange(slot, feature, function, data);
        if result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
            && !self.cleaning_up
            && runtime::shutdown_signal() == 0
        {
            return self.exchange(slot, feature, function, data).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("HID++ {slot}:{feature:02x}/{function:02x}: {e}"),
                )
            });
        }
        result
    }

    fn exchange(&mut self, slot: u8, feature: u8, function: u8, data: &[u8]) -> io::Result<Report> {
        self.sequence = self.sequence % 15 + 1;
        let command = if slot == 255 {
            function
        } else {
            function | self.sequence
        };
        let short = data.len() <= 3;
        let mut msg = [0; 20];
        msg[..4].copy_from_slice(&[if short { 0x10 } else { 0x11 }, slot, feature, command]);
        msg[4..4 + data.len()].copy_from_slice(data);
        let size = if short { 7 } else { 20 };
        if self.file.write(&msg[..size])? != size {
            return Err(io::ErrorKind::WriteZero.into());
        }
        let until = Instant::now() + Duration::from_millis(1500);
        loop {
            let r = self.receive(Some(until))?;
            if r[1] == slot
                && r[2..4] == msg[2..4]
                && (slot != 255 || feature != 0x83 || r[4] == data[0])
            {
                return Ok(r);
            }
            if r[1] == slot && matches!(r[2], 0x8f | 0xff) && r[3..5] == msg[2..4] {
                if r[2] == 0x8f && matches!(r[5], 4 | 8) {
                    return Err(io::ErrorKind::NotConnected.into());
                }
                return Err(io::Error::other(format!(
                    "HID++ request rejected ({:02x})",
                    r[5]
                )));
            }
            if (1..=6).contains(&r[1]) && (r[3] == 0 || r[2] == 0x41) {
                if self.pending.len() == 64 {
                    if self.cleaning_up {
                        continue;
                    }
                    return Err(io::Error::other("receiver event queue full"));
                }
                self.pending.push_back(r);
            }
        }
    }

    fn feature(&mut self, slot: u8, id: u16) -> io::Result<u8> {
        let index = self.request(slot, 0, 0, &id.to_be_bytes())?[4];
        if index == 0 {
            return Err(io::Error::other(format!("missing HID++ feature {id:04x}")));
        }
        Ok(index)
    }

    fn paired(&mut self, slot: u8) -> io::Result<u16> {
        let r = self.request(255, 0x83, 0xb5, &[0x50 + slot])?;
        Ok(u16::from_le_bytes([r[6], r[7]]))
    }
}

#[derive(Default, Clone, Copy)]
struct Device {
    controls: u8,
    wireless: u8,
    wheel: Option<u8>,
    held: u8,
    scrolled: bool,
}

#[derive(PartialEq, Debug)]
enum Action {
    Tap(u8),
    Wheel(bool),
}

impl Device {
    // Each controls report is a snapshot of held CIDs, not a list of new presses.
    fn input(
        &mut self,
        r: &Report,
        mut send: impl FnMut(Action) -> io::Result<()>,
    ) -> io::Result<()> {
        if r[3] != 0 {
            return Ok(());
        }
        if r[0] == 0x11 && r[2] == self.controls {
            let controls = r[4..12].as_chunks::<2>().0;
            if self.wheel.is_some() {
                let pressed = controls.contains(&FORWARD.to_be_bytes());
                if pressed != (self.held != 0) {
                    send(Action::Wheel(pressed))?;
                    if !pressed && !self.scrolled {
                        send(Action::Tap(KEYD_F9))?
                    }
                    self.held = pressed as u8;
                    self.scrolled = false;
                }
            } else {
                let mut held = 0u8;
                for cid in controls {
                    held |= match u16::from_be_bytes(*cid) {
                        DICTATION => 1,
                        EMOJI => 2,
                        SCREEN_CAPTURE => 4,
                        _ => 0,
                    };
                }
                for (i, key) in [KEYD_F9, KEYD_F16, KEYD_SYSRQ].into_iter().enumerate() {
                    let bit = 1 << i;
                    if held & bit != 0 {
                        if self.held & bit == 0 {
                            send(Action::Tap(key))?;
                        }
                        self.held |= bit;
                    } else {
                        self.held &= !bit;
                    }
                }
            }
        } else if Some(r[2]) == self.wheel && self.held != 0 {
            let steps = r[4] as i8;
            for _ in 0..steps.unsigned_abs() {
                self.scrolled = true;
                send(Action::Tap(if steps > 0 { KEYD_F17 } else { KEYD_F18 }))?;
            }
        }
        Ok(())
    }
}

fn output() -> io::Result<File> {
    let mut file = OpenOptions::new().write(true).open("/dev/uinput")?;
    linux::uinput_set_bit(file.as_fd(), linux::UinputBit::Event, linux::EV_KEY)?;
    for code in [KEYD_SYSRQ, KEYD_F9, KEYD_F16, KEYD_F17, KEYD_F18] {
        linux::uinput_set_bit(file.as_fd(), linux::UinputBit::Key, code.into())?;
    }
    file.write_all(&vkbd::uinput_descriptor(b"mehardware shortcuts", false))?;
    linux::uinput_create(file.as_fd())?;
    Ok(file)
}

fn tap(file: &mut File, key: u8) -> io::Result<()> {
    let mut bytes = [0; 4 * linux::InputEvent::SIZE];
    let events = vkbd::key_events(key, 1)
        .1
        .into_iter()
        .chain(vkbd::key_events(key, 0).1);
    for (dst, event) in bytes
        .as_chunks_mut::<{ linux::InputEvent::SIZE }>()
        .0
        .iter_mut()
        .zip(events)
    {
        dst.copy_from_slice(&event.encode());
    }
    file.write_all(&bytes)
}

impl Receiver {
    fn diverted(&mut self, n: u8, ctrl: u8, cid: u16) -> io::Result<bool> {
        let r = self.request(n, ctrl, 0x20, &cid.to_be_bytes())?;
        if r[4..6] != cid.to_be_bytes() {
            return Err(io::Error::other("unexpected control reply"));
        }
        Ok(r[6] & 1 != 0)
    }

    fn divert(&mut self, n: u8, ctrl: u8, cid: u16, on: bool) -> io::Result<()> {
        let [a, b] = cid.to_be_bytes();
        // Change only temporary diversion, leaving persistent flags and remaps alone.
        self.request(n, ctrl, 0x30, &[a, b, 2 | u8::from(on), 0, 0])?;
        if self.diverted(n, ctrl, cid)? != on {
            return Err(io::Error::other("control readback mismatch"));
        }
        Ok(())
    }

    fn configure(&mut self, n: u8, check: bool, dpi: Option<u16>) -> io::Result<Option<Device>> {
        let id = self.paired(n)?;
        if !matches!(id, MX | M650) {
            return Ok(None);
        }
        let controls = self.feature(n, 0x1b04)?;
        let wireless = self.feature(n, 0x1d4b)?;
        let mut device = Device {
            controls,
            wireless,
            ..Default::default()
        };
        let keys = if id == MX {
            &KEYS[..]
        } else {
            let wheel = self.feature(n, 0x2130)?;
            device.wheel = Some(wheel);
            if !check {
                self.request(n, wheel, 0x10, &[0])?;
                if self.request(n, wheel, 0, &[])?[4] != 0 {
                    return Err(io::Error::other("wheel diversion readback mismatch"));
                }
            }
            let sensor = self.feature(n, 0x2201)?;
            let current = self.dpi(n, sensor)?;
            if !check
                && let Some(value) = dpi
                && current != value
            {
                let [hi, lo] = value.to_be_bytes();
                self.request(n, sensor, 0x30, &[0, hi, lo])?;
                if self.dpi(n, sensor)? != value {
                    return Err(io::Error::other("DPI readback mismatch"));
                }
            }
            if check {
                println!(
                    "Signature M650 L: {current} DPI, wheel diversion {}",
                    self.request(n, wheel, 0, &[])?[4]
                );
            }
            &[FORWARD]
        };
        let mut changed = Vec::new();
        let result = keys.iter().try_for_each(|&cid| {
            let active = self.diverted(n, controls, cid)?;
            if check {
                let label = match cid {
                    DICTATION => "Dictation",
                    EMOJI => "Emoji",
                    SCREEN_CAPTURE => "Screen Capture",
                    _ => "Forward",
                };
                println!("{label}: {}", if active { "diverted" } else { "regular" });
            } else if !active {
                // The write can succeed even if the acknowledgement or readback fails.
                changed.push(cid);
                self.divert(n, controls, cid, true)?;
            }
            Ok(())
        });
        if let Err(error) = result {
            self.cleaning_up = true;
            for cid in changed.into_iter().rev() {
                let _ = self.divert(n, controls, cid, false);
            }
            self.cleaning_up = false;
            return Err(error);
        }
        Ok(Some(device))
    }

    fn dpi(&mut self, n: u8, feature: u8) -> io::Result<u16> {
        let r = self.request(n, feature, 0x20, &[0])?;
        Ok(u16::from_be_bytes([r[5], r[6]]))
    }

    fn setup(&mut self, n: u8, check: bool, dpi: Option<u16>) -> io::Result<Option<Device>> {
        match self.configure(n, check, dpi) {
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(None),
            result => result,
        }
    }

    fn listen(
        &mut self,
        devices: &mut [Option<Device>; 7],
        out: &mut File,
        dpi: Option<u16>,
    ) -> io::Result<()> {
        while runtime::shutdown_signal() == 0 {
            let r = match self.pending.pop_front() {
                Some(r) => r,
                None => self.receive(None)?,
            };
            let n = r[1];
            if !(1..=6).contains(&n) {
                continue;
            }
            let slot = &mut devices[n as usize];
            if r[2] == 0x41 && r[4] & 0x40 != 0 {
                *slot = None;
            } else if r[2] == 0x41
                || slot.is_some_and(|dev| r[2] == dev.wireless && r[3] == 0 && r[5] == 1)
            {
                let previous = slot.take();
                match self.setup(n, false, dpi) {
                    Ok(device) => *slot = device,
                    Err(error) => {
                        // Reuse old feature indices only if the same model is still paired.
                        if let Some(dev) = previous {
                            self.cleaning_up = true;
                            let model = if dev.wheel.is_some() { M650 } else { MX };
                            if self.paired(n).ok() == Some(model) {
                                *slot = Some(dev);
                            }
                        }
                        return Err(error);
                    }
                }
            } else if let Some(dev) = slot {
                let wheel = dev.wheel;
                dev.input(&r, |action| match action {
                    Action::Tap(key) => tap(out, key),
                    Action::Wheel(on) => {
                        self.request(n, wheel.unwrap(), 0x10, &[on as u8])?;
                        Ok(())
                    }
                })?;
            }
        }
        Ok(())
    }
}

pub fn run(args: &[OsString]) -> io::Result<()> {
    let (check, dpi) = match args {
        [s] if s == "-h" || s == "--help" => {
            println!(
                "mehardware logitech [--check | --dpi NUMBER]\n  --check    Read current button settings and DPI without modifying them.\n  --dpi      Set 400 to 4000 DPI in steps of 100.\nWithout options, listen for shortcuts until stopped."
            );
            return Ok(());
        }
        [] => (false, None),
        [s] if s == "--check" => (true, None),
        [flag, value] if flag == "--dpi" => {
            let dpi = value
                .to_str()
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|v| (400..=4000).contains(v) && v % 100 == 0)
                .ok_or_else(|| io::Error::other("expected 400 to 4000 DPI in steps of 100"))?;
            (false, Some(dpi))
        }
        _ => {
            return Err(io::Error::other(
                "usage: mehardware logitech [--check | --dpi NUMBER]",
            ));
        }
    };
    if check {
        let mut rx = Receiver::open()?;
        let mut online = false;
        for n in 1..=6 {
            online |= rx.setup(n, true, None)?.is_some();
        }
        return if online {
            Ok(())
        } else {
            Err(io::Error::other("wake a supported paired device and retry"))
        };
    }
    while runtime::shutdown_signal() == 0 {
        let mut rx = Receiver::wait_for_receiver()?;
        let result = serve(&mut rx, dpi);
        // A hidraw hangup can first surface as a read or write error.
        let mut fd = [linux::PollFd {
            fd: rx.file.as_raw_fd(),
            ..Default::default()
        }];
        if result.is_ok() || linux::poll(&mut fd, 0)? == 0 {
            return result;
        }
    }
    Ok(())
}

fn serve(rx: &mut Receiver, dpi: Option<u16>) -> io::Result<()> {
    let mut devices = [None; 7];
    rx.file
        .try_lock()
        .map_err(|_| io::Error::other("Bolt receiver already in use"))?;
    let mut out = output()?;
    let flags = rx.request(255, 0x81, 0, &[])?;
    let result = (|| {
        if flags[5] & 9 != 9 {
            rx.request(255, 0x80, 0, &[flags[4], flags[5] | 9, flags[6]])?;
        }
        for n in 1..=6 {
            devices[n as usize] = rx.setup(n, false, dpi)?;
        }
        eprintln!("Listening for Logi Bolt controls");
        rx.listen(&mut devices, &mut out, dpi)
    })();
    rx.cleaning_up = true;
    for (index, dev) in devices.into_iter().enumerate() {
        let Some(dev) = dev else { continue };
        let n = index as u8;
        let keys = if let Some(wheel) = dev.wheel {
            if let Err(e) = rx.request(n, wheel, 0x10, &[0]) {
                eprintln!("Bolt slot {n}: failed to restore wheel: {e}");
            }
            &[FORWARD][..]
        } else {
            &KEYS[..]
        };
        for &cid in keys {
            if let Err(e) = rx.divert(n, dev.controls, cid, false) {
                eprintln!("Bolt slot {n}: failed to restore control {cid:04x}: {e}");
            }
        }
    }
    if flags[5] & 9 != 9
        && let Err(e) = rx.request(255, 0x80, 0, &flags[4..7])
    {
        eprintln!("Failed to restore Bolt receiver flags: {e}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_readback_undoes_only_attempted_diversions() -> io::Result<()> {
        use std::os::{fd::OwnedFd, unix::net::UnixDatagram};
        let (client, peer) = UnixDatagram::pair()?;
        let mut rx = Receiver {
            file: File::from(OwnedFd::from(client)),
            pending: Default::default(),
            sequence: 7,
            cleaning_up: false,
        };
        let mut pairing = [0x11, 255, 0x83, 0xb5, 0x51, 0, 0x69, 0xb3].to_vec();
        pairing.resize(20, 0);
        peer.send(&pairing)?;
        for reply in [
            [0x10, 1, 0, 9, 8, 0, 0],
            [0x10, 1, 0, 10, 9, 0, 0],
            [0x10, 1, 0x8f, 8, 0x2a, 4, 0], // stale software ID
            [0x10, 1, 8, 0x2b, 1, 3, 1],    // already diverted
            [0x10, 1, 8, 0x2c, 1, 8, 0],
            [0x10, 1, 8, 0x3d, 1, 8, 3],
            [0x10, 1, 8, 0x2e, 1, 8, 1],
            [0x10, 1, 8, 0x2f, 1, 10, 0],
            [0x10, 1, 8, 0x31, 1, 10, 3],
            [0x10, 1, 8, 0x22, 1, 10, 0], // readback mismatch
            [0x10, 1, 8, 0x33, 1, 10, 2],
            [0x10, 1, 8, 0x24, 1, 10, 0],
            [0x10, 1, 8, 0x35, 1, 8, 2],
            [0x10, 1, 8, 0x26, 1, 8, 0],
        ] {
            peer.send(&reply)?;
        }
        assert!(rx.setup(1, false, None).is_err());
        peer.set_nonblocking(true)?;
        let mut writes = Vec::new();
        let mut msg = [0; 20];
        while peer.recv(&mut msg).is_ok() {
            if msg[3] & 0xf0 == 0x30 {
                writes.push((msg[5], msg[6]));
            }
        }
        assert_eq!(writes, [(8, 3), (10, 3), (10, 2), (8, 2)]);
        Ok(())
    }

    fn replay(mut device: Device, packets: &[[u8; 6]]) -> Vec<Action> {
        let mut actions = Vec::new();
        for packet in packets {
            let mut r = [0; 20];
            r[..6].copy_from_slice(packet);
            device
                .input(&r, |a| {
                    actions.push(a);
                    Ok(())
                })
                .unwrap();
        }
        actions
    }

    #[test]
    fn only_the_first_press_emits_a_shortcut() {
        let keyboard = Device {
            controls: 8,
            ..Default::default()
        };
        let press = [0x11, 1, 8, 0, 1, 3];
        let up = [0x11, 1, 8, 0, 0, 0];
        let reports = [
            press,
            press,
            up,
            [0x11, 1, 8, 0x20, 1, 8],
            [0x11, 1, 8, 0, 1, 8],
            up,
            [0x11, 1, 8, 0, 1, 10],
        ];
        assert_eq!(
            replay(keyboard, &reports),
            [
                Action::Tap(KEYD_F9),
                Action::Tap(KEYD_F16),
                Action::Tap(KEYD_SYSRQ)
            ]
        );
    }

    #[test]
    fn scrolling_cancels_click_and_restores_the_wheel() {
        use Action::*;
        let mouse = Device {
            controls: 8,
            wheel: Some(11),
            ..Default::default()
        };
        let down = [0x11, 2, 8, 0, 0, 0x56];
        let up = [0x11, 2, 8, 0, 0, 0];
        let scroll = [0x11, 2, 11, 0, 2, 0];
        assert_eq!(
            replay(
                mouse,
                &[
                    down,
                    down,
                    scroll,
                    [0x11, 2, 11, 0, 255, 0],
                    up,
                    scroll,
                    down,
                    up
                ]
            ),
            [
                Wheel(true),
                Tap(KEYD_F17),
                Tap(KEYD_F17),
                Tap(KEYD_F18),
                Wheel(false),
                Wheel(true),
                Wheel(false),
                Tap(KEYD_F9)
            ]
        );
    }
}
