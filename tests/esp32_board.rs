//! The `esp32` board (Blockstream Jade v1.1), end to end.
//!
//! A bare-metal app image (`tests/esp32/program.rs`, built with the Xtensa
//! core's own assembler) is put at flash offset 0x10000 and booted by the
//! board's boot stand-in, as Jade's firmware would be. It prints on UART0
//! out of a flash-mapped string, reads the eFuse MAC, calls into
//! flash-mapped code, drives a GPIO, takes three TIMG0 alarms through the
//! interrupt matrix while sleeping in `WAITI`, paints the ST7789 by SPI DMA,
//! and starts the APP CPU. The test reads back what each step left, hashes
//! the panel, and snapshots mid-run to resume to the same state.

#![cfg(all(feature = "machine-esp32", feature = "std"))]

mod common;

#[allow(dead_code)]
#[path = "esp32/harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "esp32/program.rs"]
mod program;

use harness::{APP_OFFSET, Board, board, flash_with};
use program::{APP_MAGIC, ESP32, IROM_MAGIC, expected, image, slot};

/// The panel's hash once the program has painted it. Recorded from this
/// model; any change to it is a change in what reaches the glass.
const FRAME: u64 = 0x5c49_3576_9c7a_3435;

fn jade() -> Board {
    board("esp32", &flash_with(&image(ESP32, APP_OFFSET)), (135, 240))
}

#[test]
fn a_blank_flash_realizes_and_parks_at_the_stand_in_rom() {
    let mut b = board("esp32", &[], (135, 240));
    let mut out = Vec::new();
    b.run_us(500, &mut out);
    assert!(out.is_empty());
    // The stand-in ROM's reset vector is `j .`, and its window vectors are
    // the ISA manual's.
    assert_eq!(b.peek(0x4000_0400) & 0x00ff_ffff, 0x00ff_ff06);
}

#[test]
fn a_bare_metal_app_drives_the_uart_timer_gpio_display_and_app_cpu() {
    let mut b = jade();
    let mut out = Vec::new();
    b.run_us(10_000, &mut out);
    let text = String::from_utf8_lossy(&out);
    assert_eq!(text, expected(ESP32));
    let dram = ESP32.dram;
    // The eFuse MAC words, as the controller shows them.
    assert_eq!(b.peek(dram + slot::MAC_LO), b.peek(0x3ff5_a004));
    assert_eq!(b.peek(dram + slot::MAC_HI), b.peek(0x3ff5_a008));
    assert_eq!(
        b.peek(dram + slot::MAC_HI) & 0xffff,
        0x240a,
        "Espressif's OUI"
    );
    assert_eq!(
        b.peek(dram + slot::IROM),
        IROM_MAGIC,
        "flash-mapped code ran"
    );
    assert_ne!(b.peek(dram + slot::GPIO) & (1 << 2), 0, "GPIO 2 reads high");
    assert_eq!(b.peek(dram + slot::TICKS), 3);
    assert_eq!(b.peek(dram + slot::APP_MARK), APP_MAGIC);
    assert_eq!(b.peek(dram + slot::APP_PRID), 0xabab, "the APP CPU's PRID");
    let hash = b.frame_hash();
    println!("esp32 frame hash: {hash:#018x}");
    assert_ne!(
        hash,
        board("esp32", &[], (135, 240)).frame_hash(),
        "painted"
    );
    assert_eq!(hash, FRAME);
    // The whole glass, down to its last row.
    assert!(b.row_painted(0) && b.row_painted(b.size.1 - 1));
}

#[test]
fn a_snapshot_mid_run_resumes_to_the_same_state() {
    let mut a = jade();
    let mut out_a = Vec::new();
    a.run_us(8_000, &mut out_a);
    let end = a.machine.state_hash().expect("a hash");

    let mut b = jade();
    let mut out_b = Vec::new();
    b.run_us(2_500, &mut out_b);
    let bytes = b.machine.save().expect("the board snapshots");
    let mid = b.machine.state_hash().expect("a hash");

    let mut c = jade();
    c.machine.load(&bytes).expect("the snapshot loads");
    assert_eq!(c.machine.state_hash().expect("a hash"), mid);
    let mut out_c = out_b.clone();
    b.run_us(5_500, &mut out_b);
    c.run_us(5_500, &mut out_c);
    assert_eq!(b.machine.state_hash().expect("a hash"), end);
    assert_eq!(c.machine.state_hash().expect("a hash"), end);
    assert_eq!(out_c, out_a);
    assert_eq!(c.frame_hash(), a.frame_hash());
}

#[test]
fn direct_boot_checksums_reserved_segments_without_mapping_them() {
    use rsemu_dev_esp32::boot::{Image, build_image};
    let mut padding = vec![0x55; 0x1cfc];
    padding[0] = 0xff;
    let image = build_image(
        0,
        ESP32.iram,
        &[
            (0, padding),
            (4, vec![0x22; 16]),
            (ESP32.iram, vec![0x06, 0xff, 0xff, 0]), // j .
            (ESP32.dram, 0x1234_5678u32.to_le_bytes().to_vec()),
        ],
    );
    assert!(Image::parse(&image).unwrap().checksum_ok);
    let mut damaged = image.clone();
    damaged[32] ^= 1;
    assert!(!Image::parse(&damaged).unwrap().checksum_ok);
    let mut b = board("esp32", &flash_with(&image), (135, 240));
    b.run_us(1_000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 0x1234_5678);
}

#[test]
fn only_a_direct_app_gets_the_clock_handoff() {
    let mut app = jade();
    app.run_us(1_000, &mut Vec::new());
    assert_eq!(app.peek(0x3ff4_80b0), 0x0028_0028);
    assert_eq!(app.peek(0x3ff4_80b4), 0x4c4b_4c4b);
    let mut flash = vec![0xff; 0x1000];
    flash.extend_from_slice(&rsemu_dev_esp32::boot::build_image(
        0,
        ESP32.iram,
        &[(ESP32.iram, vec![0x06, 0xff, 0xff, 0])],
    ));
    let mut loader = board("esp32", &flash, (135, 240));
    loader.run_us(1_000, &mut Vec::new());
    assert_eq!(loader.peek(ESP32.iram), 0x00ff_ff06);
    assert_eq!(loader.peek(0x3ff4_80b0), 0);
    assert_eq!(loader.peek(0x3ff4_80b4), 0);
}

#[test]
fn spi1_reads_dio_and_qio_at_the_requested_address() {
    use rsemu_core::space::MemAttrs;
    use rsemu_core::value::Width;

    // Distinct bytes at A and A/16 expose the four-bit shift in #287.
    let mut flash = vec![0xff; 0x10000];
    flash[0xa180..0xa184].copy_from_slice(&[0x11, 0x23, 0x45, 0x67]);
    flash[0x0a18..0x0a1c].copy_from_slice(&[1, 2, 3, 4]);
    let b = board("esp32", &flash, (135, 240));
    let mem = b.machine.space("mem").unwrap();
    let write = |off: u32, v: u32| {
        mem.write(
            u64::from(0x3ff4_2000 + off),
            Width::U32,
            u64::from(v),
            MemAttrs::DEFAULT,
        )
        .unwrap();
    };
    // ESP-IDF puts four mode bits in the 28-bit address and finishes
    // the mode byte with the first clocks of the dummy phase.
    for (cmd, ctrl, cycles) in [(0xbb, 1 << 23, 2), (0xbb, 1 << 23, 4), (0xeb, 1 << 24, 5)] {
        write(0x08, ctrl);
        write(0x1c, 0xf000_0000);
        write(0x20, (27 << 26) | (cycles - 1));
        write(0x24, (7 << 28) | cmd);
        write(0x04, 0x00a1_80ff);
        write(0x2c, 31);
        write(0, 1 << 18);
        assert_eq!(
            b.peek(0x3ff4_2080),
            0x6745_2311,
            "opcode {cmd:#x}, {cycles} clocks"
        );
    }
}

#[test]
fn a_qio_bootloader_can_select_the_flash_pins() {
    let mut flash = vec![0xff; 0x1000];
    flash.extend_from_slice(&program::rom_calls(ESP32, &[0x4006_1ddc]));
    let mut b = board("esp32", &flash, (135, 240));
    b.run_us(1_000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 1);
}
