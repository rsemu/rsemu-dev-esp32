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
#[path = "esp32/encrypted.rs"]
mod encrypted;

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

#[test]
fn task_cleanup_closes_its_own_streams_through_the_rom() {
    use rsemu_cpu_xtensa::asm::Asm;
    use rsemu_dev_esp32::boot::build_image;

    // A global reent with four FILE slots. __sinit takes three for the
    // task's standard streams. The fourth belongs to another task.
    let task = ESP32.dram;
    let global = task + 0x100;
    let files = task + 0x200;
    let local = task + 0x400;
    let table = task + 0x500;
    let mut a = Asm::new(ESP32.iram);
    let arg = a.mark();
    a.word(task);
    let init = a.mark();
    a.word(0x4000_1e38);
    let stub = a.here();
    a.entry(1, 32);
    a.movi(2, 0);
    a.retw();
    a.align(4, 0);
    let close = a.here();
    a.entry(1, 32);
    a.l32i(4, 2, 240);
    a.addi(4, 4, 1);
    a.s32i(4, 2, 240);
    a.movi(2, -1); // A close error must not stop cleanup.
    a.retw();
    a.align(4, 0);
    let pc = a.here();
    a.entry(1, 64);
    a.l32r(10, arg);
    a.l32r(8, init);
    a.callx(2, 8);
    a.l32r(10, arg);
    // __sinit leaves the task's own glue empty. Add another FILE there.
    a.movi(4, 1);
    a.s32i(4, 10, 220);
    a.l32i(4, 10, 248);
    a.s32i(4, 10, 224);
    a.l32i(8, 10, 40); // task->__cleanup
    a.callx(2, 8);
    // The closed slots must not be visited a second time.
    a.l32r(10, arg);
    a.l32i(8, 10, 40);
    a.callx(2, 8);
    a.l32r(4, arg);
    a.movi(5, 1);
    a.s32i(5, 4, 244);
    let spin = a.mark();
    a.j(spin);

    let mut data = vec![0; 0x600];
    let mut set = |at, word: u32| {
        let i = (at - task) as usize;
        data[i..i + 4].copy_from_slice(&word.to_le_bytes());
    };
    set(global + 216 + 4, 4);
    set(global + 216 + 8, files);
    set(files + 3 * 104 + 12, 4);
    set(task + 248, local);
    set(local + 12, 4);
    set(local + 48, close);
    for slot in [25, 27, 29, 33] {
        set(table + 4 * slot, stub); // newlib lock callbacks
    }
    set(table + 4 * 19, close);
    let image = build_image(
        0,
        pc,
        &[
            (ESP32.iram, a.finish()),
            (task, data),
            (0x3ffa_e0b0, global.to_le_bytes().to_vec()),
            (0x3ffa_e024, table.to_le_bytes().to_vec()),
        ],
    );
    let mut b = board("esp32", &flash_with(&image), (135, 240));
    let mut out = Vec::new();
    b.run_us(1_000, &mut out);
    assert_eq!(b.peek(task + 40), 0x4000_1d48);
    assert_eq!(b.peek(task + 244), 1, "{}", String::from_utf8_lossy(&out));
    assert_eq!(b.peek(task + 240), 4);
    for i in 0..3 {
        assert_eq!(b.peek(files + 104 * i + 12) & 0xffff, 0);
    }
    assert_eq!(b.peek(files + 3 * 104 + 12), 4);
    assert_eq!(b.peek(local + 12), 0);
}

#[test]
fn iomux_pulls_apply_to_released_unwired_pads_and_survive_restore() {
    use rsemu_core::{space::MemAttrs, value::Width};
    const GPIO: u64 = 0x3ff4_4000;
    const MUX: u64 = 0x3ff4_9000;
    const ROWS: u32 = (1 << 21) | (1 << 26) | (1 << 27);
    let mut b = board("esp32", &[], (135, 240));
    let write = |b: &Board, addr, width, data| {
        b.machine
            .space("mem")
            .unwrap()
            .write(addr, width, data, MemAttrs::DEFAULT)
            .unwrap();
    };
    let level = |b: &Board| b.peek(GPIO as u32 + 0x3c) & ROWS;
    assert_eq!(level(&b), 0);
    // GPIO21, GPIO26 and GPIO27 have non-consecutive pad registers.
    for off in [0x7c, 0x28, 0x2c] {
        write(&b, MUX + off + 1, Width::U8, 1);
    }
    assert_eq!(level(&b), ROWS);
    let saved = b.machine.save().unwrap();
    write(&b, GPIO + 0x24, Width::U32, 1 << 21);
    assert_eq!(level(&b), ROWS & !(1 << 21));
    write(&b, GPIO + 0x28, Width::U32, 1 << 21);
    assert_eq!(level(&b), ROWS);
    write(&b, MUX + 0x28, Width::U32, 1 << 7);
    assert_eq!(level(&b), ROWS & !(1 << 26));
    write(&b, GPIO + 0x08, Width::U32, 1 << 26);
    write(&b, GPIO + 0x24, Width::U32, 1 << 26);
    assert_eq!(level(&b), ROWS);
    write(&b, MUX + 0x2c, Width::U32, 0);
    b.machine.load(&saved).unwrap();
    assert_eq!(level(&b), ROWS);
    assert_eq!(b.peek(MUX as u32 + 0x28), 1 << 8);
}

#[test]
fn after_an_esp_restart_the_app_cpu_waits_for_its_new_entry() {
    let (image, app) = program::restart_image();
    let b = board("esp32", &flash_with(&image), (135, 240));
    assert_restart(b, app);
}

fn assert_restart(mut b: Board, app: u32) {
    use rsemu_core::space::MemAttrs;
    use rsemu_core::value::Width;

    const RTC: u32 = 0x3ff4_8000;
    const STALL: u32 = RTC + 0xac;
    const BOOT: u32 = 0x3ff0_0038;
    let write = |b: &Board, addr: u32, value: u32| {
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
    };
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 1);
    write(&b, BOOT, app);
    for &(addr, value) in ESP32.release {
        write(&b, addr, value);
    }
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram + 4), 1);

    // ESP-IDF v5.1.2 esp_restart_noos on core 0. Reset and stall
    // core 1, clear its entry, then reset both CPUs through RTC_CNTL.
    let options = b.peek(RTC) & !3;
    write(&b, ESP32.dram, 0xdead_beef);
    write(&b, RTC, options | 1 << 4);
    write(&b, STALL, 0x21 << 20);
    write(&b, RTC, options | 2);
    write(&b, BOOT, 0);
    write(&b, RTC, options | 2 | 1 << 4);
    write(&b, RTC, options | 2 | 1 << 5);
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 1, "PRO reloaded its data and ran");
    assert_eq!(b.peek(ESP32.dram + 4), 1, "APP stays stalled");

    // start_other_core unstalls before setting the address. Run the
    // second CPU in between, when the clock gate is already enabled.
    write(&b, STALL, 0);
    write(&b, RTC, options);
    b.run_us(1000, &mut Vec::new());
    assert_eq!(
        b.peek(ESP32.dram + 4),
        1,
        "APP must wait for a nonzero entry"
    );
    write(&b, BOOT, app);
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram + 4), 2, "APP started again");
}

#[test]
fn pro_software_reset_reenters_the_loader_from_the_rom_call() {
    let image = program::self_reset_image();
    for offset in [0x1000, APP_OFFSET] {
        let mut flash = vec![0xff; offset as usize];
        flash.extend_from_slice(&image);
        let mut b = board("esp32", &flash, (135, 240));
        b.run_us(2_000, &mut Vec::new());
        assert_eq!(b.peek(ESP32.dram + 4), 2, "boot count at {offset:#x}");
        assert_eq!(b.peek(ESP32.dram), 0x1234_5678, "data was reloaded");
        assert_eq!(b.peek(0x3ff4_8034) & 0x3f, 0x0c, "software CPU reset");
    }
}

/// The core takes its own reset as the instruction completes. Even a
/// fraction of a scheduler round can see several trips through the ROM.
#[test]
fn a_reboot_loop_keeps_entering_the_loader() {
    use rsemu_dev_esp32::boot::last_attempt;

    let mut b = board(
        "esp32",
        &flash_with(&program::reboot_loop_image()),
        (135, 240),
    );
    b.machine
        .step_until(rsemu_core::clock::GlobalTime::from_nanos(10_000))
        .unwrap();
    let mut seen = last_attempt(&b.machine, "boot").unwrap().number;
    assert!(seen > 1, "a CPU reset waited for the next scheduler round");
    for _ in 0..4 {
        b.run_us(5_000, &mut Vec::new());
        let attempt = last_attempt(&b.machine, "boot").unwrap();
        assert!(attempt.result.is_ok());
        assert_eq!(attempt.failures, 0);
        assert_eq!(attempt.reset_causes, [12, 12]);
        assert!(attempt.number > seen, "stopped at {seen}");
        seen = attempt.number;
        assert_eq!(b.peek(0x3ff4_8034) & 0xfff, 12 | 12 << 6);
    }
    assert!(seen >= 8, "{seen} boots in 20 ms");
}

/// PSRAM retains its bus mode across a CPU restart. An ESP32 driver must
/// leave QPI before it can read the ID in single-line SPI mode again.
#[test]
fn spi1_can_leave_qpi_on_both_psram_clock_routes() {
    use rsemu_core::space::MemAttrs;
    use rsemu_core::value::Width;

    let b = jade();
    let mem = b.machine.space("mem").unwrap();
    let store = |addr: u32, v: u32| {
        mem.write(u64::from(addr), Width::U32, u64::from(v), MemAttrs::DEFAULT)
            .unwrap();
    };
    let spi = |off: u32, value| store(0x3ff4_2000 + off, value);
    spi(0x34, 5); // CS1
    let read_id = || {
        spi(0x1c, 0xd000_0000);
        spi(0x20, 23 << 26);
        spi(0x24, (7 << 28) | 0x9f);
        spi(0x04, 0);
        spi(0x2c, 31);
        spi(0, 1 << 18);
        b.peek(0x3ff4_2080) & 0xff_ffff
    };
    let send = |word, bits: u32, mode| {
        spi(0x1c, (1 << 27) | mode);
        spi(0x28, bits - 1);
        spi(0x80, word);
        spi(0, 1 << 18);
    };
    const QIO: u32 = 1 << 15;
    let id = 0x20_5d0d;
    assert_eq!(read_id(), id);
    send(0x35, 8, 0);
    send(0xf5, 8, 0); // single-line F5 is ignored
    assert_eq!(read_id(), 0xff_ffff);
    send(0xf500, 16, QIO); // no clock delay on the direct route
    assert_eq!(read_id(), 0xff_ffff);
    send(0xf5, 8, QIO);
    assert_eq!(read_id(), id);

    // Two clocks of pad delay through the GPIO matrix, ESP-IDF v5.1.2
    // components/esp_psram/esp32/esp_psram_impl_quad.c (DCLK at 40 MHz).
    send(0x35, 8, 0);
    for (pin, signal) in [(28, 0), (29, 224), (17, 225)] {
        store(0x3ff4_4530 + pin * 4, signal);
    }
    for (signal, pin) in [(224, 28), (225, 29)] {
        store(0x3ff4_4130 + signal * 4, 0x80 | pin);
    }
    send(0xf500, 16, QIO);
    assert_eq!(read_id(), id);
}

#[test]
fn early_restart_reenters_the_loader_before_app_cpu_release() {
    for system in [false, true] {
        let image = program::early_reset_image(system);
        for offset in [0x1000, APP_OFFSET] {
            let mut flash = vec![0xff; offset as usize];
            flash.extend_from_slice(&image);
            let mut b = board("esp32", &flash, (135, 240));
            b.run_us(2000, &mut Vec::new());
            assert_eq!(
                b.peek(0x3ff4_804c),
                2,
                "system {system}, offset {offset:#x}"
            );
            assert_eq!(b.peek(ESP32.dram), 0x1234_5678);
            let reason = if system { 3 } else { 12 };
            assert_eq!(b.peek(0x3ff4_8034) & 0xfff, reason | reason << 6);
            let attempt = rsemu_dev_esp32::boot::last_attempt(&b.machine, "boot").unwrap();
            assert_eq!(attempt.number, 2);
            assert_eq!(attempt.failures, 0);
            assert_eq!(attempt.reset_causes, [reason, reason]);
            let report = attempt.result.as_ref().unwrap();
            assert_eq!(report.offset, offset.into());
            assert_eq!(report.bootloader, offset == 0x1000);
        }
    }
}

/// Run in release mode with --ignored --exact --nocapture. A fixed amount
/// of guest time and a DRAM sentinel keep the two sides comparable.
#[test]
#[ignore = "wall-clock benchmark"]
fn benchmark_software_restart() {
    use rsemu_core::space::MemAttrs;
    use rsemu_core::value::Width;
    use std::time::Instant;

    let (image, _) = program::restart_image();
    for size in ["4M", "16M"] {
        let mut b = harness::board_with_params(
            "esp32",
            &flash_with(&image),
            (135, 240),
            &[("flash-size", size)],
        );
        let interval = rsemu_core::clock::GlobalTime::from_nanos(50_000);
        b.machine.step_until(interval).unwrap();
        let options = b.peek(0x3ff4_8000);
        let mut samples = [0; 7];
        for elapsed in &mut samples {
            let start = Instant::now();
            for _ in 0..64 {
                let mem = b.machine.space("mem").unwrap();
                mem.write(ESP32.dram.into(), Width::U32, 3, MemAttrs::DEFAULT)
                    .unwrap();
                mem.write(
                    0x3ff4_8000,
                    Width::U32,
                    (options | 1 << 5).into(),
                    MemAttrs::DEFAULT,
                )
                .unwrap();
                b.machine
                    .step_until(b.machine.now().saturating_add(interval))
                    .unwrap();
                assert_eq!(b.peek(ESP32.dram), 1);
            }
            *elapsed = start.elapsed().as_nanos() / 64;
        }
        samples.sort_unstable();
        println!("{size} median {} ns/restart ({samples:?})", samples[3]);
    }
}

#[test]
fn a_checkpoint_in_the_boot_trampoline_keeps_the_pending_call_target() {
    harness::check_trampoline(jade(), jade(), rsemu_dev_esp32::boot::ESP32_TRAMPOLINE);
}

#[test]
fn checkpoint_after_the_rtc_reset_pulse_still_restarts_pro() {
    use rsemu_core::space::MemAttrs;
    use rsemu_core::value::Width;
    use rsemu_dev_esp32::boot::last_attempt;

    let (image, _) = program::restart_image();
    let make = || board("esp32", &flash_with(&image), (135, 240));
    let mut b = make();
    b.run_us(1000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 1);
    const OPTIONS: u32 = 0x3ff4_8000;
    let reset = b.peek(OPTIONS) | (1 << 5);
    let space = b.machine.space("mem").unwrap();
    for (addr, value) in [(ESP32.dram, 0xdead_beef), (OPTIONS, reset)] {
        space
            .write(
                u64::from(addr),
                Width::U32,
                u64::from(value),
                MemAttrs::DEFAULT,
            )
            .unwrap();
    }
    // The wire is low again. Only the PRO CPU knows it owes a restart.
    assert_eq!(b.peek(OPTIONS) & (1 << 5), 0);
    let mut resumed = make();
    resumed.machine.load(&b.machine.save().unwrap()).unwrap();
    b.run_us(5000, &mut Vec::new());
    resumed.run_us(5000, &mut Vec::new());
    assert_eq!(b.peek(ESP32.dram), 1);
    assert_eq!(resumed.peek(ESP32.dram), 1, "PRO must reload the image");
    assert_eq!(
        last_attempt(&resumed.machine, "boot").unwrap().reset_causes[0],
        12
    );
    assert_eq!(
        b.machine.state_hash().unwrap(),
        resumed.machine.state_hash().unwrap()
    );
}
