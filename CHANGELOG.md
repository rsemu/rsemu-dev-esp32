# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

`rsemu-dev-esp32` was split out of [`rsemu`](https://github.com/rsemu/rsemu) after
rsemu 0.0.29. For the history of this code before 0.1.0, see
[rsemu's changelog](https://github.com/rsemu/rsemu/blob/master/CHANGELOG.md).

## [Unreleased]
## [0.2.18](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.17...v0.2.18) - 2027-01-01

### Added

- count ESP32 software and RTC watchdog resets and capture APP release addresses
## [0.2.17](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.16...v0.2.17) - 2027-01-01

### Added

- report ESP32 loader outcomes, reset causes and APP hold signals
## [0.2.16](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.15...v0.2.16) - 2026-12-31

### Fixed

- *(esp32)* require Xtensa reset latch restoration across a checkpoint
## [0.2.15](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.14...v0.2.15) - 2026-12-31

### Fixed

- *(boot)* preserve the ESP32 and S3 trampoline across checkpoint restore
## [0.2.14](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.13...v0.2.14) - 2026-12-30

### Added

- *(boot)* expose ESP32 reset causes and loader failures in the monitor
## [0.2.13](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.12...v0.2.13) - 2026-12-21

### Added

- *(esp32)* report image loader attempts across CPU resets
- *(esp32)* connect classic flash encryption to SPI1, the cache and boot

### Fixed

- *(esp32)* report 0x0B for an ESP32 MWDT1 CPU reset

### Other

- *(esp32)* keep a guest that restarts on every boot entering the loader
## [0.2.12](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.11...v0.2.12) - 2026-12-20

### Other

- *(esp32)* load only the occupied flash span on each restart
- *(esp32)* reboot a guest through the ROM before APP clock release
## [0.2.11](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.10...v0.2.11) - 2026-12-20

### Added

- *(esp32s3)* boot encrypted synthetic images and route ROM writes through SPI1
- *(esp32s3)* encrypt SPI1 flash programs and cached external memory with XTS-AES-128
## [0.2.10](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.9...v0.2.10) - 2026-12-20

### Fixed

- *(esp32)* clock quad PSRAM writes across software restarts
## [0.2.9](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.8...v0.2.9) - 2026-12-20

### Added

- *(sha)* hash ESP32-S3 blocks from GDMA
- *(aes)* run ESP32-S3 block modes through GDMA
## [0.2.8](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.7...v0.2.8) - 2026-12-20

### Fixed

- *(boot)* wait for the APP entry after a software restart
## [0.2.7](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.6...v0.2.7) - 2026-12-20

### Added

- *(rom)* model S3 eFuse staging reset and RS check bytes

### Fixed

- *(efuse)* restore the ESP32 and S3 read and program opcodes
## [0.2.6](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.5...v0.2.6) - 2026-12-20

### Fixed

- *(gpio)* apply IO_MUX pulls to unwired ESP32 and S3 inputs
## [0.2.5](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.4...v0.2.5) - 2026-12-20

### Added

- *(sens)* complete ESP32-S3 RTC ADC single conversions

### Fixed

- *(gpio)* release ESP32 pads when GPIO drive is disabled
- *(rom)* close ESP32 newlib streams when a task is deleted
## [0.2.4](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.3...v0.2.4) - 2026-12-20

### Fixed

- *(rom)* report the ESP32-S3 boot print settings
- *(rom)* return from QIO flash pin selection
- *(spi)* align partial address bytes before the dummy phase
- *(i2s)* put single camera samples in the upper halfword
- *(uart)* report ESP32 FIFO read and write positions
- *(boot)* handle reserved app segments and pass the ESP32 clock rates
- *(dmadesc)* restore snapshots between DMA descriptors

### Other

- *(i2s)* restore a board with an idle camera DMA list
## [0.2.3](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.2...v0.2.3) - 2026-12-13

### Other

- build sibling crates only for components that need them
- publish releases using crates.io trusted publishing
- import split crates directly in ESP32
- align contributor guidance with the split repositories
- show a runnable catalog example and the local checkout layout
## [0.2.2](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.1...v0.2.2) - 2026-12-13

### Added

- *(machine)* register the family version with the catalog
- expose the crate version for snapshot metadata

### Other

- require rsemu-core 0.2.3 for versioned registration
## [0.2.1](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.2.0...v0.2.1) - 2026-12-12

### Other

- point links that left with the split at their homes
- move the ESP32 and ESP32-S3 board tests from rsemu
- point the usage snippet at the 0.2 series
## [0.2.0](https://github.com/rsemu/rsemu-dev-esp32/compare/v0.1.0...v0.2.0) - 2026-12-11

### Other

- start the 0.2 series with rsemu-core 0.2
- ask for every rsemu crate at 0.2
## [0.1.0](https://github.com/rsemu/rsemu-dev-esp32/releases/tag/v0.1.0) - 2026-12-09

### Added

- First release as a crate of its own, split out of [rsemu](https://github.com/rsemu/rsemu) (`docs/split/design.md`, Phase B). The code's history is rsemu's: see its changelog.
