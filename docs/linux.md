# Linux keyboard setup

## Arch Linux

With Rust, Make, scdoc and the Arch build packages installed, run these commands in a clean checkout.

```sh
cargo fetch --locked
bash packaging/build
sudo pacman -U .tmp/package/*.pkg.tar.zst
```

The package keeps the `keyd-rust` command and service. It needs `getent`, `/dev/input` and `/dev/uinput`.
Stop the original keyd daemon before starting the service.

## Configuration

Create `/etc/keyd-rust/default.conf`, or reuse a keyd config:

```sh
sudo install -d /etc/keyd-rust && sudoedit /etc/keyd-rust/default.conf
```

```ini
[ids]
*

[main]
esc = capslock
capslock = esc
rightcontrol = layer(arrows)

[arrows]
i = up
j = left
k = down
l = right
```

The example swaps Escape/Caps Lock and makes Right Control+i/j/k/l arrows.
Validate before starting:

```sh
sudo keyd-rust check && sudo systemctl enable --now keyd-rust
```

After edits, run `sudo keyd-rust check && sudo keyd-rust reload`.
Without systemd, run `keyd-rust` as root through your init system.

## Syntax

Files use `.conf` and start with `[ids]`. `sudo keyd-rust monitor` shows IDs and
pressed keys; `keyd-rust list-keys` lists all names. `#` starts a comment line.
The last binding wins.

| Binding | What it does |
| --- | --- |
| `a = b` | Map A to B. |
| `a = C-c` | Send Ctrl+C. |
| `j+k = esc` | J and K together produce Escape. |
| `f1 = macro(hello space world enter)` | Type "hello world", then Enter. |
| `rightcontrol = layer(arrows)` | Hold the `arrows` layer. |
| `space = overload(shift, space)` | Tap Space or hold Shift. |
| `f2 = overloadd(arrows, tab, esc, 250)` | Tap Tab, double tap Escape or hold `arrows`. |
| `a = noop` | Disable A. |

Prefixes are `C` Control, `A` Alt, `S` Shift, `M` Meta/Super and `G` AltGr.
Combine them as `C-S-z`. Bind Ctrl+J with `j = ...` in `[control]`, not `C-j = ...`.

For `overloadd`, choose a timeout in milliseconds. The second press must start
before the first release's deadline, then finish within its own timeout.
A lone tap waits; holding activates the layer immediately.

| Syntax | Purpose |
| --- | --- |
| `[ids]` | `*` matches all keyboards; ID selects one; `-ID` after `*` excludes it. |
| `[main]` / `[arrows]` | Default bindings / custom layer. Unmapped keys are unchanged. |
| `[arrows:C]` | Control on unbound keys; explicit bindings omit it. |
| `[control+shift]` | Both layers active. Define custom components first. |
| `oneshot(shift)` / `toggle(arrows)` | Layer for the next key / turn a layer on or off. |
| `clear()` | Clear toggled and oneshot layers. |
| `[name:layout]` / `setlayout(name)` | Defines / selects a layout. |
| `[global]` | Options, such as `chord_timeout = 50`. |
| `[aliases]` | Shared key names. |
| `include common` | Load from `/etc/keyd-rust/` or installed data, after `[ids]`. |

## Help and recovery

Hold **Backspace + Escape + Enter** to stop the daemon if the keyboard becomes
unusable. Fix the config and restart. Read errors with `sudo journalctl -eu keyd-rust`.

Only use trusted configs. `command(...)` runs as the daemon's user, usually root.
Treat `keyd-rust` group membership as root access.

Read the [manual](keyd-rust.scdoc), or `man keyd-rust`, for all actions, options
and Unicode setup. More examples are in [examples](../examples/) and the
[application mapper](keyd-rust-application-mapper.scdoc) manual.

## Differences from keyd

| Comparison | Original keyd | keyd-rust |
| --- | --- | --- |
| Implementation | C daemon, some Python tools | Rust, no C engine or bridge |
| Double tap action | No `overloadd` | Tap, double tap, immediate held layer; configurable timing |
| Device removal | Keeps removed-device descriptors | Closes them |


MIT license. See [LICENSE](../LICENSE).
