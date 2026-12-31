//! The `esp32s3` board (Blockstream Jade Plus), end to end.
//!
//! A bare-metal app image (`tests/esp32/program.rs`, built with the Xtensa
//! core's own assembler) is put at flash offset 0x10000 and booted by the
//! board's boot stand-in, as Jade Plus's firmware would be. It prints on
//! UART0 out of a flash-mapped string, reads the eFuse MAC, calls into
//! flash-mapped code, drives a GPIO, maps a PSRAM page through the MMU and
//! writes it, takes three system-timer alarms through the interrupt matrix
//! while sleeping in `WAITI`, paints the ST7789 through SPI3 and GDMA, and
//! starts core 1. The test reads back what each step left, hashes
//! the panel, and snapshots mid-run to resume to the same state.

#![cfg(all(feature = "machine-esp32s3", feature = "std"))]

mod common;

#[allow(dead_code)]
#[path = "esp32/harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "esp32/program.rs"]
mod program;

use harness::{APP_OFFSET, Board, board, flash_with};
use program::{APP_MAGIC, ESP32S3, IROM_MAGIC, PSRAM_MAGIC, expected, image, slot};

/// The panel's hash once the program has painted it. Recorded from this
/// model; any change to it is a change in what reaches the glass.
const FRAME: u64 = 0x40ca_d68e_4bd1_8efa;

fn jade() -> Board {
    board(
        "esp32s3",
        &flash_with(&image(ESP32S3, APP_OFFSET)),
        (170, 320),
    )
}

#[test]
fn a_blank_flash_realizes_and_parks_at_the_stand_in_rom() {
    let mut b = board("esp32s3", &[], (170, 320));
    let mut out = Vec::new();
    b.run_us(500, &mut out);
    assert!(out.is_empty());
    // The stand-in ROM's reset vector is `j .`, and its window vectors are
    // the ISA manual's.
    assert_eq!(b.peek(0x4000_0400) & 0x00ff_ffff, 0x00ff_ff06);
}

#[test]
fn a_bare_metal_app_drives_the_uart_timer_gpio_psram_display_and_core_1() {
    let mut b = jade();
    let mut out = Vec::new();
    b.run_us(10_000, &mut out);
    let text = String::from_utf8_lossy(&out);
    assert_eq!(text, expected(ESP32S3));
    let dram = ESP32S3.dram;
    // The eFuse MAC words, as the controller shows them.
    assert_eq!(b.peek(dram + slot::MAC_LO), b.peek(0x6000_7044));
    assert_eq!(b.peek(dram + slot::MAC_HI), b.peek(0x6000_7048));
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
    assert_eq!(b.peek(dram + slot::APP_PRID), 0xabab, "core 1's PRID");
    // The PSRAM: what the program read back, and what is in the window.
    assert_eq!(b.peek(dram + slot::PSRAM), PSRAM_MAGIC);
    assert_eq!(b.peek(0x3c10_0008), PSRAM_MAGIC);
    let hash = b.frame_hash();
    println!("esp32s3 frame hash: {hash:#018x}");
    assert_ne!(
        hash,
        board("esp32s3", &[], (170, 320)).frame_hash(),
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
fn the_rtc_adc_calibration_poll_completes_on_both_units() {
    use rsemu_cpu_xtensa::asm::Asm;
    use rsemu_dev_esp32::boot::build_image;

    // ESP32-S3 TRM v1.8, registers 39.11 and 39.15. Software selects
    // channel 0, starts a conversion, waits for DONE and clears START.
    let idle = (1 << 31) | (1 << 19) | (1 << 18);
    let mut a = Asm::new(ESP32S3.iram);
    let sens = a.mark();
    a.word(0x6000_8800);
    let dst = a.mark();
    a.word(ESP32S3.dram);
    let config = a.mark();
    a.word(idle);
    let start = a.mark();
    a.word(idle | (1 << 17));
    let pc = a.here();
    a.entry(1, 32);
    a.l32r(2, sens);
    a.l32r(3, dst);
    a.l32r(4, config);
    a.l32r(5, start);
    for (ctrl, slot) in [(0x0c, 0), (0x30, 8)] {
        a.s32i(4, 2, ctrl);
        a.s32i(5, 2, ctrl);
        let wait = a.mark();
        a.l32i(6, 2, ctrl);
        a.bbci(6, 16, wait);
        a.s32i(6, 3, slot);
        a.s32i(4, 2, ctrl);
        a.l32i(6, 2, ctrl);
        a.s32i(6, 3, slot + 4);
    }
    let spin = a.mark();
    a.j(spin);
    let image = build_image(0, pc, &[(ESP32S3.iram, a.finish())]);
    let mut b = board("esp32s3", &flash_with(&image), (170, 320));
    b.run_us(1_000, &mut Vec::new());
    for slot in [0, 8] {
        let addr = ESP32S3.dram + slot;
        assert_eq!(b.peek(addr), idle | (1 << 17) | (1 << 16));
        assert_eq!(b.peek(addr + 4), idle);
    }
}

#[test]
fn the_rom_reads_the_uart_and_usb_boot_print_configuration() {
    let image = program::rom_calls(ESP32S3, &[0x4000_1f98, 0x4000_1f80, 0x4000_1f8c]);
    let mut b = board("esp32s3", &flash_with(&image), (170, 320));
    b.run_us(1_000, &mut Vec::new());
    let config = b.peek(0x6000_703c);
    assert_eq!(b.peek(ESP32S3.dram), 1);
    assert_eq!(b.peek(ESP32S3.dram + 4), (config >> 6) & 3);
    assert_eq!(b.peek(ESP32S3.dram + 8), (config >> 2) & 1);
    assert_eq!(b.peek(ESP32S3.dram + 12), (config >> 2) & 1);
}

#[test]
fn iomux_s3_pulls_use_the_linear_pad_map_in_both_gpio_banks() {
    use rsemu_core::{space::MemAttrs, value::Width};
    let b = board("esp32s3", &[], (170, 320));
    let mem = b.machine.space("mem").unwrap();
    for pin in [21, 48] {
        let addr = 0x6000_9004 + 4 * pin;
        mem.write(addr, Width::U32, 1 << 8, MemAttrs::DEFAULT)
            .unwrap();
        let input = 0x6000_403c + 4 * (pin as u32 / 32);
        assert_ne!(b.peek(input) & (1 << (pin % 32)), 0);
        mem.write(addr, Width::U32, 1 << 7, MemAttrs::DEFAULT)
            .unwrap();
        assert_eq!(b.peek(input) & (1 << (pin % 32)), 0);
    }
}

#[test]
fn the_efuse_rom_helpers_encode_block3_and_clear_only_the_staging_words() {
    let mut b = board(
        "esp32s3",
        &flash_with(&program::efuse_user_data()),
        (170, 320),
    );
    let mut out = Vec::new();
    b.run_us(1000, &mut out);
    let dram = ESP32S3.dram;
    assert_eq!(b.peek(dram + 48), 1, "{}", String::from_utf8_lossy(&out));
    // Independent polynomial division of bytes 00..1f followed by
    // twelve zeroes by the degree-12 generator, in increasing byte order.
    assert_eq!(b.peek(dram + 32), 0x0d47_4ca0);
    assert_eq!(b.peek(dram + 36), 0x03b2_fc3f);
    assert_eq!(b.peek(dram + 40), 0x13f4_e9da);
    assert_eq!(b.peek(dram + 44), 0xa5a5_a5a5);
    for off in (0..32).step_by(4) {
        let i = off as u8;
        let expected = u32::from_le_bytes([i, i + 1, i + 2, i + 3]);
        assert_eq!(b.peek(dram + off), expected);
        assert_eq!(b.peek(0x6000_707c + off), expected, "BLOCK3 + {off:#x}");
    }
    for off in (0..44).step_by(4) {
        assert_eq!(b.peek(0x6000_7000 + off), 0, "staging + {off:#x}");
    }
    assert_eq!(b.peek(0x6000_71cc), 0x5aa5);
    assert_eq!(b.peek(0x6000_71d8) & 3, 3, "READ_DONE and PGM_DONE");
}

const DMA: u32 = 0x6003_f000;
const DESC: u32 = 0x3fc8_8000;

fn write(b: &Board, addr: u32, value: u32) {
    use rsemu_core::space::MemAttrs;
    use rsemu_core::value::Width;
    b.machine
        .space("mem")
        .unwrap()
        .write(
            u64::from(addr),
            Width::U32,
            u64::from(value),
            MemAttrs::DEFAULT,
        )
        .unwrap();
}

#[test]
fn aes_uses_the_boards_gdma_in_both_directions() {
    // FIPS 197 Appendix C.1, in the S3's memory byte order.
    const AES: u32 = 0x6003_a000;
    let b = board("esp32s3", &[], (170, 320));
    for i in 0..4 {
        write(&b, AES + i * 4, 0x0302_0100 + i * 0x0404_0404);
        write(&b, DESC + 0x100 + i * 4, 0x3322_1100 + i * 0x4444_4444);
    }
    write(&b, DESC, 0xc001_0010); // owner, EOF, length and size 16
    write(&b, DESC + 4, DESC + 0x100);
    write(&b, DESC + 8, 0);
    write(&b, DESC + 16, 0x8000_0010);
    write(&b, DESC + 20, DESC + 0x200);
    write(&b, DESC + 24, 0);
    write(&b, DMA + 0xa8, 6);
    write(&b, DMA + 0x48, 6);
    write(&b, DMA + 0x80, (1 << 21) | (DESC & 0xfffff));
    write(&b, DMA + 0x20, (1 << 22) | ((DESC + 16) & 0xfffff));
    write(&b, AES + 0x90, 1);
    write(&b, AES + 0x98, 1);
    write(&b, AES + 0x48, 1);
    assert_eq!(b.peek(AES + 0x4c), 2);
    assert_eq!(b.peek(DESC + 16), 0x4001_0010, "RX returned with EOF");
    assert_eq!(
        std::array::from_fn(|i| b.peek(DESC + 0x200 + 4 * i as u32)),
        [0xd8e0_c469, 0x3004_7b6a, 0x80b7_cdd8, 0x5ac5_b470]
    );
    write(&b, AES + 0xb8, 1);
    assert_eq!(b.peek(AES + 0x4c), 0);
}

#[test]
fn sha_uses_the_boards_gdma_transmit_channel() {
    const SHA: u32 = 0x6003_b000;
    let b = board("esp32s3", &[], (170, 320));
    // NIST SHA-256("abc") with the guest's FIPS 180-4 padding.
    for i in 0..16 {
        let word = match i {
            0 => 0x8063_6261,
            15 => 0x1800_0000,
            _ => 0,
        };
        write(&b, DESC + 0x100 + 4 * i, word);
    }
    write(&b, DESC, 0xc004_0040);
    write(&b, DESC + 4, DESC + 0x100);
    write(&b, DESC + 8, 0);
    write(&b, DMA + 0xa8, 7);
    write(&b, DMA + 0x80, (1 << 21) | (DESC & 0xfffff));
    write(&b, SHA, 2);
    write(&b, SHA + 0x0c, 1);
    write(&b, SHA + 0x1c, 1);
    assert_eq!(b.peek(SHA + 0x18), 0);
    assert_eq!(
        std::array::from_fn(|i| b.peek(SHA + 0x40 + 4 * i as u32)),
        [
            0xbf16_78ba,
            0xeacf_018f,
            0xde40_4141,
            0x2322_ae5d,
            0xa361_03b0,
            0x9c7a_1796,
            0x61ff_10b4,
            0xad15_00f2
        ]
    );
    assert_ne!(b.peek(DMA + 0x68) & 2, 0, "GDMA OUT_EOF");
}

fn encrypted_board() -> Board {
    harness::board_with_params(
        "esp32s3",
        &[],
        (170, 320),
        &[
            ("flash-encryption", "true"),
            ("flash-size", "512K"),
            ("seed", "4815"),
        ],
    )
}

fn program_app(b: &Board, mut app: Vec<u8>) {
    use rsemu_core::{space::MemAttrs, value::Width};
    const XTS: u32 = 0x600c_c000;
    const SPI1: u32 = 0x6000_2000;
    const CTRL: u32 = 0x600c_004c;
    let space = b.machine.space("mem").unwrap();
    let wr = |a: u32, v: u32| {
        space
            .write(a.into(), Width::U32, v.into(), MemAttrs::DEFAULT)
            .unwrap()
    };
    app.resize(app.len().next_multiple_of(64), 0xff);
    wr(CTRL, 1);
    wr(XTS + 0x40, 2);
    wr(XTS + 0x44, 0);
    for (i, chunk) in app.as_chunks::<64>().0.iter().enumerate() {
        let offset = APP_OFFSET + 64 * i as u32;
        for (j, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            wr(XTS + 4 * j as u32, u32::from_le_bytes(*word));
        }
        wr(XTS + 0x48, offset);
        wr(XTS + 0x4c, 1);
        assert_eq!(b.peek(XTS + 0x58), 2);
        wr(XTS + 0x50, 1);
        assert_eq!(b.peek(XTS + 0x58), 3);
        wr(SPI1, 1 << 30);
        wr(SPI1 + 4, (64 << 24) | offset);
        wr(SPI1, 1 << 25);
        wr(XTS + 0x54, 1);
    }
    wr(CTRL, 0);
}

#[test]
fn blank_flash_can_be_programmed_by_xts_and_booted_through_the_s3_cache() {
    let mut b = encrypted_board();
    program_app(&b, image(ESP32S3, APP_OFFSET));
    let mut out = Vec::new();
    b.run_us(10000, &mut out);
    assert_eq!(String::from_utf8_lossy(&out), expected(ESP32S3));
    assert_eq!(b.peek(ESP32S3.dram + slot::IROM), IROM_MAGIC);
    assert_eq!(b.peek(ESP32S3.dram + slot::PSRAM), PSRAM_MAGIC);
    let snapshot = b.machine.save().unwrap();
    let mut restored = encrypted_board();
    restored.machine.load(&snapshot).unwrap();
    assert_eq!(restored.peek(0x3c10_0008), PSRAM_MAGIC);
    assert_eq!(
        restored.machine.state_hash().unwrap(),
        b.machine.state_hash().unwrap()
    );
}

#[test]
fn the_s3_rom_rejects_misalignment_and_encrypts_across_a_page() {
    use rsemu_core::{space::MemAttrs, value::Width};
    let mut b = encrypted_board();
    program_app(&b, program::s3_rom_encrypted_write());
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32S3.dram), 1);
    assert_eq!(b.peek(ESP32S3.dram + 4), 1);
    assert_eq!(b.peek(ESP32S3.dram + 8), 0);
    assert_eq!(b.peek(0x600c_004c) & 1, 0);
    b.machine
        .space("mem")
        .unwrap()
        .write(0x600c_5000, Width::U32, 3, MemAttrs::DEFAULT)
        .unwrap();
    for i in 0u32..16 {
        assert_eq!(b.peek(0x3c00_00e0 + 4 * i), 0x0403_0201 + i * 0x0404_0404);
    }
}

#[test]
fn s3_rom_encrypted_program_without_a_minted_key_returns_an_error() {
    use rsemu_core::{space::MemAttrs, value::Width};
    let mut b = board(
        "esp32s3",
        &flash_with(&program::s3_rom_encrypted_write()),
        (170, 320),
    );
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32S3.dram), 1);
    assert_eq!(b.peek(ESP32S3.dram + 8), 1);
    b.machine
        .space("mem")
        .unwrap()
        .write(0x600c_5000, Width::U32, 3, MemAttrs::DEFAULT)
        .unwrap();
    assert_eq!(b.peek(0x3c00_00e0), u32::MAX);
}

#[test]
fn s3_encrypted_boot_does_not_retry_a_plaintext_app() {
    let mut b = harness::board_with_params(
        "esp32s3",
        &flash_with(&image(ESP32S3, APP_OFFSET)),
        (170, 320),
        &[
            ("flash-encryption", "true"),
            ("flash-size", "512K"),
            ("seed", "4815"),
        ],
    );
    let mut out = Vec::new();
    b.run_us(10_000, &mut out);
    assert!(out.is_empty());
    assert_ne!(b.peek(ESP32S3.dram + slot::IROM), IROM_MAGIC);
    let attempt = rsemu_dev_esp32::boot::last_attempt(&b.machine, "boot").unwrap();
    assert_eq!(attempt.failures, 1);
    assert_eq!(attempt.reset_causes, [1, 1]);
    assert!(attempt.result.is_err());
}

#[test]
fn a_checkpoint_in_the_boot_trampoline_keeps_the_pending_call_target() {
    harness::check_trampoline(jade(), jade(), rsemu_dev_esp32::boot::TRAMPOLINE);
}
