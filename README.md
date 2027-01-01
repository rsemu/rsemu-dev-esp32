# rsemu-dev-esp32

[![CI](https://github.com/rsemu/rsemu-dev-esp32/actions/workflows/ci.yml/badge.svg)](https://github.com/rsemu/rsemu-dev-esp32/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rsemu-dev-esp32.svg)](https://crates.io/crates/rsemu-dev-esp32)
[![docs.rs](https://img.shields.io/docsrs/rsemu-dev-esp32)](https://docs.rs/rsemu-dev-esp32)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

ESP32 and ESP32-S3 peripherals and boards for the rsemu emulator.

Part of [rsemu](https://github.com/rsemu/rsemu), a multiplatform emulator in
pure Rust built bottom-up on a generic framework. rsemu is split into one
crate per family (CPU cores, device families, buses, host frontends), each in
its own repository under [github.com/rsemu](https://github.com/rsemu), so a
program can depend on exactly the parts it runs. `rsemu` itself is the CLI and
browser frontend over all of them.

## Using it

Add these dependencies to `Cargo.toml`.

```toml
[dependencies]
rsemu-core = "0.2"
rsemu-dev-esp32 = { version = "0.2", features = ["dev-esp32"] }
```

Put this in `src/main.rs` and run `cargo run` to check the registered classes.

```rust
use rsemu_core::machine::Catalog;

fn main() -> rsemu_core::Result<()> {
    let mut catalog = Catalog::new();
    rsemu_dev_esp32::register(&mut catalog)?;
    assert!(catalog.registry().get("esp32.gpio").is_some());
    Ok(())
}
```

Component features include `dev-esp32`, `machine-esp32`, `machine-esp32s3`.
The default features are `std` and `dev-esp32`. See [Cargo.toml](Cargo.toml)
for the full feature list. For a `no_std` build with `alloc`, set
`default-features = false` on both dependencies and keep the component features
you need.

The rsemu dependencies declared by this crate are `rsemu-float`, `rsemu-core`,
`rsemu-bus`, `rsemu-cpu-xtensa`, `rsemu-dev-storage`, `rsemu-dev-display`,
`rsemu-dev-periph`, `rsemu-dev-usb`.

## Boot checkpoints

Both boards save the 256-byte trampoline in the `esp32.boot` device chunk.
This allows a fresh machine to resume between the ROM loader selecting a flash
image and the PRO core calling its entry point. Older version 1 boot chunks
still load, but omitted the trampoline. Take a new checkpoint outside that
short interval when migrating an older run. Loading leaves the previous
boot attempt out of the monitor diagnostics until the next boot.

## Diagnosing a restart

Compare two calls to `Machine::diagnostics()` across the reset.
The `boot` device counts completed loader `attempts` and `failures`.
If the count stays fixed, the loader has yet to complete another attempt.
An `outcome` of `failed` includes `load_error`. A `loaded` result includes
the image offset, entry point, bootloader flag and segment counts.
It confirms placement of the image, not execution of its entry point.
On restore the local counts survive and `outcome` returns to `none`.

Both boards expose the PRO and APP reset causes at loader entry on
`boot` and their current values on `rtc`. For example, `0x0c` indicates
a software CPU reset. Check `rtc.app_stall` alongside the classic ESP32's
`dport.app_hold`. DPORT can hold APP in reset, gate its clock or stall
it independently of the RTC controller. The DPORT fields distinguish
these cases and include the programmed APP boot address.

Short reset pulses can come and go between samples. On both parts,
`rtc.sw_pro_resets`, `rtc.sw_app_resets` and `rtc.sw_system_resets` count
software reset requests. The matching `rtc.wdt_pro_resets`,
`rtc.wdt_app_resets` and `rtc.wdt_system_resets` count requests from
the RTC watchdog. Timer group watchdogs are separate. Several requests
can precede a single boot attempt.

On the classic ESP32, `dport.app_releases` counts guest writes that
take the DPORT hold line from high to low. This includes an unstall.
`dport.last_release_addr` captures the APP boot address at that edge,
even if the guest later clears the register. Check the release count
before interpreting a zero address. The RTC can still hold the CPU,
and a release alone does not establish that the application ran.

These counters and the captured address describe observations in this
machine instance. They survive reset and stay local across snapshot
loads. Loading or announcing the control lines creates no new events.

## Developing

Clone [rsemu-dev](https://github.com/rsemu/rsemu-dev) and run these commands
from its root.

```sh
./clone-all.sh
cd crates/rsemu-dev-esp32
cargo test --all-features
```

The script checks out the crates side by side and writes
`crates/.cargo/config.toml`. Run Cargo inside the crate directory to use
the local dependencies. Each checkout has its own Git history.

See [the project guidelines](https://github.com/rsemu/rsemu/blob/master/CLAUDE.md)
for design rules, source provenance and commit conventions.

## License

MIT. See [LICENSE](LICENSE).
