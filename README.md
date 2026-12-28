<p align="center"><img src="assets/logo.svg" width="112" height="112" alt="mehardware"></p>
<h1 align="center">mehardware</h1>
<p align="center">Remap keys with a text file. Use layers, tap and hold, and Logi Bolt shortcuts on Linux.</p>
<p align="center">
  <a href="#quick-start"><img alt="Linux, macOS and Windows" src="https://img.shields.io/badge/Linux_%C2%B7_macOS_%C2%B7_Windows-75659a?style=flat-square"></a>
  <a href="https://rustup.rs"><img alt="Rust 1.98.1" src="https://img.shields.io/badge/Rust-1.98.1-b4befe?style=flat-square"></a>
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-ff8338?style=flat-square"></a>
</p>

## Quick start

Install [Rust with rustup](https://rustup.rs), then try the included Caps Lock and Escape swap.

```sh
git clone https://github.com/WhiteHades/mehardware.git
cd mehardware
cargo build --release --locked
cargo run --release --locked -- check examples/swap.conf
```

The check leaves your keyboard unchanged. Edit [swap.conf](examples/swap.conf) to change the bindings.

```ini
[ids]
*

[main]
capslock = esc
esc = capslock
```

## Linux

Install Make to build the Linux keyboard service.
Existing `keyd-rust` users can keep their configuration, service and commands.

```sh
make
sudo make install-built
sudo install -D -m 644 examples/swap.conf /etc/keyd-rust/swap.conf
sudo mehardware check
sudo systemctl enable --now keyd-rust
```

Use the example on a fresh install. If you have a configuration, edit that file instead.
After edits, run `sudo mehardware check && sudo mehardware reload`.
Stop other keyboard remappers before starting the service. Only install trusted configurations.
See [layers, tap and hold, macros and recovery](docs/linux.md).

## macOS and Windows

Use simple one-to-one mappings in `[main]`. The system applies them to all keyboards.
Keep the file so you can undo the same mappings.

```sh
./target/release/mehardware apply examples/swap.conf
./target/release/mehardware remove examples/swap.conf
```

Run the first command to apply. Save the second for when you want to undo the change.
Windows changes affect every user. Build first, then run the compiled program as administrator and restart Windows after each change.
On macOS, mappings last until restart or the last keyboard disconnects.
These backends need testing on physical machines. Layers and Bolt controls currently require Linux.

## Logi Bolt on Linux

Connect one Bolt receiver with an MX Keys Mini or Signature M650 L.
On systems with systemd and udev, grant the active desktop session access to the Bolt control interface and virtual input.
Anyone with access to `/dev/uinput` can send keyboard events. Only grant access on a trusted desktop.

```sh
sudo install -Dm644 packaging/70-mehardware.rules /etc/udev/rules.d/70-mehardware.rules
sudo udevadm control --reload
sudo udevadm trigger --action=change --settle --subsystem-match=hidraw --subsystem-match=misc --sysname-match="hidraw*" --sysname-match=uinput
```

Wake the devices, then check the receiver.

```sh
./target/release/mehardware logitech --check
```

Stop other button managers before starting the service. Run these commands as your desktop user.

```sh
make install-logitech
systemctl --user enable --now mehardware-logitech.service
```

Bind the output keys in your desktop settings.

| Control | Output |
| --- | --- |
| Screen Capture | Print Screen |
| Dictation or a click on the front mouse button | F9 |
| Emoji | F16 |
| Hold the front mouse button and scroll up or down | F17 or F18 per notch |

To stop, run `systemctl --user disable --now mehardware-logitech.service`.
For a foreground session with a fixed mouse sensitivity, run
`./target/release/mehardware logitech --dpi 4000` instead.

[Linux manual](docs/keyd-rust.scdoc) · [Examples](examples/) · [Security](SECURITY.md) · [MIT license](LICENSE)

The Linux keyboard engine is a Rust port of [keyd](https://github.com/rvaiya/keyd) by Raheman Vaiya.
