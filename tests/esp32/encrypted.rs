//! Classic ESP32 SPI1, cache, boot and ROM integration on synthetic NOR.
use super::*;
use rsemu_core::{space::MemAttrs, value::Width};
use rsemu_dev_esp32::boot::last_attempt;

const CTRL: u32 = 0x3ff0_00c8;
const ENC: u32 = 0x3ff5_b000;
const DONE: u32 = ENC + 0x28;
const SPI1: u32 = 0x3ff4_2000;
const MMU: u32 = 0x3ff1_0000;
const DROM: u32 = 0x3f40_0000;

fn encrypted_board(seed: &str, flash: &[u8]) -> Board {
    harness::board_with_params(
        "esp32",
        flash,
        (135, 240),
        &[
            ("flash-encryption", "true"),
            ("flash-size", "512K"),
            ("seed", seed),
        ],
    )
}

fn wr(b: &Board, addr: u32, value: u32) {
    b.machine
        .space("mem")
        .unwrap()
        .write(addr.into(), Width::U32, value.into(), MemAttrs::DEFAULT)
        .unwrap();
}

fn stage(b: &Board, addr: u32, data: &[u8; 32]) {
    for (i, word) in data.as_chunks::<4>().0.iter().enumerate() {
        wr(b, ENC + 4 * i as u32, u32::from_le_bytes(*word));
    }
    wr(b, ENC + 0x24, addr);
    wr(b, ENC + 0x20, 1);
}

fn program(b: &Board, addr: u32) {
    wr(b, SPI1, 1 << 30);
    wr(b, SPI1 + 4, (32 << 24) | addr);
    wr(b, SPI1, 1 << 25);
}

fn raw(b: &Board, addr: u32) -> [u32; 8] {
    wr(b, SPI1 + 0x2c, 255);
    wr(b, SPI1 + 4, addr);
    wr(b, SPI1, 1 << 31);
    core::array::from_fn(|i| b.peek(SPI1 + 0x80 + 4 * i as u32))
}

fn installed(offset: u32, mut data: Vec<u8>) -> Board {
    let b = encrypted_board("4815", &[]);
    data.resize(data.len().next_multiple_of(32), 0xff);
    wr(&b, CTRL, 0x101);
    for (i, chunk) in data.as_chunks::<32>().0.iter().enumerate() {
        let addr = offset + 32 * i as u32;
        stage(&b, addr, chunk);
        assert_eq!(b.peek(DONE), 1);
        program(&b, addr);
        assert_eq!(b.peek(DONE), 0);
    }
    wr(&b, CTRL, 0);
    b
}

#[test]
fn spi1_consumes_one_matching_line_and_cache_tracks_raw_nor() {
    let mut b = encrypted_board("4815", &[]);
    let addr = 0x2_ffe0;
    let data = [0x5a; 32];
    stage(&b, addr, &data);
    assert_eq!(b.peek(DONE), 0);
    wr(&b, CTRL, 0x101);
    stage(&b, addr + 1, &data);
    assert_eq!(b.peek(DONE), 0);
    stage(&b, addr, &data);
    assert_eq!(b.peek(DONE), 1);
    assert_eq!(b.peek(ENC), 0);
    let pending = b.machine.save().unwrap();
    program(&b, addr + 32);
    assert_eq!(raw(&b, addr + 32), [u32::MAX; 8]);
    wr(&b, CTRL, 0);
    assert_eq!(b.peek(DONE), 0);
    b.machine.load(&pending).unwrap();
    assert_eq!(b.peek(DONE), 1);
    program(&b, addr);
    assert_eq!(b.peek(DONE), 0);
    let ciphertext = raw(&b, addr);
    assert_ne!(ciphertext, [u32::MAX; 8]);
    assert_ne!(ciphertext, [0x5a5a_5a5a; 8]);
    program(&b, addr);
    assert_eq!(raw(&b, addr), ciphertext);
    stage(&b, addr + 32, &data);
    program(&b, addr + 32);
    assert_ne!(raw(&b, addr + 32), ciphertext);
    wr(&b, CTRL, 0);
    wr(&b, MMU, 2);
    wr(&b, MMU + 4, 3);
    for i in 0..16 {
        assert_eq!(b.peek(DROM + 0xffe0 + 4 * i), 0x5a5a_5a5a);
    }
    let full = b.machine.save().unwrap();
    wr(&b, SPI1, 1 << 30);
    wr(&b, SPI1 + 4, addr + 32);
    wr(&b, SPI1, 1 << 24);
    assert_eq!(raw(&b, addr + 32), [u32::MAX; 8]);
    assert_ne!(b.peek(DROM + 0x10000), 0x5a5a_5a5a);
    b.machine.load(&full).unwrap();
    assert_eq!(b.peek(DROM + 0x10000), 0x5a5a_5a5a);
    assert!(encrypted_board("4816", &[]).machine.load(&full).is_err());
}

#[test]
fn flash_boot_maps_both_cores_and_executes_irom() {
    let app = image(ESP32, APP_OFFSET);
    let mut b = installed(APP_OFFSET, app.clone());
    let mut out = Vec::new();
    b.run_us(10000, &mut out);
    assert_eq!(String::from_utf8_lossy(&out), expected(ESP32));
    assert_eq!(b.peek(ESP32.dram + slot::IROM), IROM_MAGIC);
    let mut plain = encrypted_board("4815", &flash_with(&app));
    out.clear();
    plain.run_us(10000, &mut out);
    assert!(out.is_empty());
    assert_ne!(plain.peek(ESP32.dram + slot::IROM), IROM_MAGIC);
}

#[test]
fn rom_write_crosses_a_page_and_checks_alignment_and_key() {
    let app = program::classic_rom_encrypted_write();
    let mut b = installed(APP_OFFSET, app.clone());
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 1);
    assert_eq!(b.peek(ESP32.dram + 4), 1);
    assert_eq!(b.peek(ESP32.dram + 8), 0);
    assert_eq!(b.peek(CTRL) & 0x101, 0);
    wr(&b, MMU, 3);
    for i in 0..16 {
        assert_eq!(b.peek(DROM + 0xe0 + 4 * i), 0x0403_0201 + i * 0x0404_0404);
    }
    let mut plain = board("esp32", &flash_with(&app), (135, 240));
    plain.run_us(1000, &mut Vec::new());
    assert_eq!(plain.peek(ESP32.dram), 1);
    assert_eq!(plain.peek(ESP32.dram + 8), 1);
    assert_eq!(raw(&plain, 0x3_00e0), [u32::MAX; 8]);
}

#[test]
fn both_reset_calls_reload_from_either_offset() {
    for system in [false, true] {
        let reason = if system { 3 } else { 12 };
        for offset in [0x1000, APP_OFFSET] {
            let mut b = installed(offset, program::early_reset_image(system));
            b.run_us(2000, &mut Vec::new());
            let attempt = last_attempt(&b.machine, "boot").unwrap();
            assert_eq!(attempt.number, 2);
            assert_eq!(attempt.result.as_ref().unwrap().offset, u64::from(offset));
            assert_eq!(b.peek(0x3ff4_804c), 2);
            assert_eq!(b.peek(ESP32.dram), 0x1234_5678);
            assert_eq!(b.peek(0x3ff4_8034) & 0xfff, reason | (reason << 6));
        }
    }
}

#[test]
fn restart_holds_app_until_a_new_entry_is_published() {
    let (image, app) = program::restart_image();
    assert_restart(installed(APP_OFFSET, image), app);
}

#[test]
fn storage_configuration_is_fixed_across_fuse_program_and_restore() {
    const FUSE: u32 = 0x3ff5_a000;
    let b = encrypted_board("4815", &[]);
    assert_eq!((b.peek(FUSE) >> 20) & 0x7f, 1);
    assert_eq!(b.peek(FUSE + 0x14) >> 28, 15);
    for i in 0..8 {
        assert_eq!(b.peek(FUSE + 0x38 + 4 * i), 0);
        wr(&b, FUSE + 0x98 + 4 * i, u32::MAX);
    }
    wr(&b, FUSE + 0x1c, 0x7f << 20);
    wr(&b, FUSE + 0x34, 3);
    wr(&b, FUSE + 0xfc, 0x5a5a);
    wr(&b, FUSE + 0x104, 2);
    wr(&b, FUSE + 0xfc, 0x5aa5);
    wr(&b, FUSE + 0x104, 1);
    assert_eq!((b.peek(FUSE) >> 20) & 0x7f, 1);
    assert_eq!(b.peek(FUSE + 0x18) & 3, 0);
    let mut fresh = encrypted_board("4815", &[]);
    fresh.machine.load(&b.machine.save().unwrap()).unwrap();
}

#[test]
fn distinguish_a_missing_reset_from_a_failed_image_reload() {
    use rsemu_core::Diagnostic;

    let sample = |machine: &rsemu_core::machine::Machine| {
        let fields = machine.diagnostics();
        assert_eq!(fields, machine.diagnostics());
        fields
            .into_iter()
            .filter_map(|(path, field)| (path == "boot").then_some(field))
            .collect::<Vec<_>>()
    };
    let (image, _) = program::restart_image();
    let mut b = installed(APP_OFFSET, image);
    assert!(last_attempt(&b.machine, "boot").is_none());
    assert_eq!(
        sample(&b.machine),
        [
            Diagnostic::new("attempts", 0),
            Diagnostic::new("failures", 0),
            Diagnostic::new("outcome", "none"),
        ]
    );
    b.run_us(2000, &mut Vec::new());
    let loaded = last_attempt(&b.machine, "boot").unwrap();
    assert_eq!(loaded.number, 1);
    assert_eq!(loaded.failures, 0);
    assert_eq!(loaded.reset_causes, [1, 1]);
    assert_eq!(
        loaded.result.as_ref().unwrap().offset,
        u64::from(APP_OFFSET)
    );
    assert!(last_attempt(&b.machine, "cpu0").is_none());
    let saved = b.machine.save().unwrap();
    let reset = b.peek(0x3ff4_8000) | (1 << 5);
    // Erasing the header leaves the CPU running until it requests a reset.
    wr(&b, SPI1, 1 << 30);
    wr(&b, SPI1 + 4, APP_OFFSET);
    wr(&b, SPI1, 1 << 24);
    assert_eq!(last_attempt(&b.machine, "boot").unwrap(), loaded);
    wr(&b, 0x3ff4_8000, reset);
    b.run_us(2000, &mut Vec::new());
    let failed = last_attempt(&b.machine, "boot").unwrap();
    assert_eq!(failed.number, 2);
    assert_eq!(failed.failures, 1);
    assert_eq!(failed.reset_causes, [12, 1]);
    let fields = sample(&b.machine);
    assert!(fields.contains(&Diagnostic::new("outcome", "failed")));
    assert!(fields.contains(&Diagnostic::new("pro_reset_at_boot", "0x0c")));
    assert!(fields.contains(&Diagnostic::new(
        "load_error",
        failed.result.as_ref().unwrap_err()
    )));
    assert!(!fields.iter().any(|f| f.name == "entry"));
    let view = format!("{:#?}", b.machine.device("boot").unwrap().device());
    assert!(
        view.contains("attempts: 2") && view.contains("load_error"),
        "{view}"
    );
    let rtc = format!("{:#?}", b.machine.device("rtc").unwrap().device());
    assert!(rtc.contains("pro_reset: 0x0c"), "{rtc}");
    assert!(failed.result.as_ref().unwrap_err().contains("0x10000"));
    assert_eq!(b.peek(0x3ff4_8034) & 63, 12);
    b.machine.load(&saved).unwrap();
    assert!(last_attempt(&b.machine, "boot").is_none());
    assert_eq!(
        sample(&b.machine),
        [
            Diagnostic::new("attempts", 2),
            Diagnostic::new("failures", 1),
            Diagnostic::new("outcome", "none"),
        ]
    );
    wr(&b, 0x3ff4_8000, reset);
    b.run_us(2000, &mut Vec::new());
    let again = last_attempt(&b.machine, "boot").unwrap();
    assert_eq!(again.number, 3);
    assert_eq!(again.failures, 1);
    assert_eq!(again.reset_causes, [12, 1]);
    let view = format!("{:#?}", b.machine.device("boot").unwrap().device());
    assert!(
        view.contains("image_offset: 0x10000") && !view.contains("load_error"),
        "{view}"
    );
    assert_eq!(again.result, loaded.result);
    let fields = sample(&b.machine);
    assert!(fields.contains(&Diagnostic::new("outcome", "loaded")));
    assert!(fields.contains(&Diagnostic::new("image_offset", "0x10000")));
    assert!(fields.contains(&Diagnostic::new("attempts", 3)));
    assert!(!fields.iter().any(|f| f.name == "load_error"));
}
