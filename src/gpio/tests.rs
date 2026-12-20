use super::*;
use crate::testutil::{Probe, probe_wire, snapshot_round_trip};
use rsemu_core::wire::{Drive, Pull, Wire, WireIdAllocator};

fn w(g: &Gpio, off: u32, v: u32) {
    Regs(Arc::clone(&g.shared)).write(off, v, !0);
}

#[test]
fn an_enabled_simple_output_drives_its_wire() {
    for chip in [Chip::Esp32, Chip::Esp32S3] {
        let g = Gpio::with_chip(chip, 0x13);
        let p13 = Probe::new();
        let p33 = Probe::new();
        g.connect("out13", probe_wire(&p13)).unwrap();
        g.connect("out33", probe_wire(&p33)).unwrap();
        g.announce("");
        w(&g, OUT + 4, 1 << 13);
        assert!(!p13.high(), "not enabled");
        w(&g, ENABLE + 4, 1 << 13);
        assert!(p13.high());
        assert_eq!(g.peek(IN) & (1 << 13), 1 << 13, "reads back");
        w(&g, OUT + 8, 1 << 13);
        assert!(!p13.high());
        w(&g, ENABLE1 + 4, 1 << 1);
        w(&g, OUT1 + 4, 1 << 1);
        assert!(p33.high());
        // A peripheral signal selected: the GPIO latch no longer drives.
        let lay = layout(chip);
        w(&g, lay.out_sel0 + 4 * 33, 63);
        assert!(!p33.high());
        assert_eq!(g.peek(STRAP), 0x13);
    }
}

#[test]
fn releasing_a_pad_is_distinct_from_driving_low() {
    for chip in [Chip::Esp32, Chip::Esp32S3] {
        let g = Gpio::with_chip(chip, 0);
        let id = WireIdAllocator::new().alloc();
        let wire = Wire::builder().source(id).resolved(Pull::Up).build_shared();
        let pad = WireSource::new(wire, id);
        g.connect("out33", pad.clone()).unwrap();
        g.announce("");
        assert_eq!(pad.drive_state(), Drive::HiZ);
        assert_eq!(pad.net_level(), Level::High);
        w(&g, ENABLE1 + 4, 2);
        assert_eq!(pad.drive_state(), Drive::Low);
        assert_eq!(pad.net_level(), Level::Low);
        let sel = layout(chip).out_sel0 + 4 * 33;
        w(&g, sel, 63); // Unmodelled peripheral.
        assert_eq!(pad.drive_state(), Drive::HiZ);
        w(&g, sel, SIMPLE_OUTPUT | (1 << 9)); // OUT_INV_SEL
        assert_eq!(pad.drive_state(), Drive::High);
        w(&g, ENABLE1 + 8, 2);
        assert_eq!(pad.drive_state(), Drive::HiZ);
        w(&g, ENABLE1 + 4, 2);
        g.reset(ResetKind::Warm);
        assert_eq!(pad.drive_state(), Drive::HiZ);
    }
}

#[test]
fn a_matrix_key_only_pulls_its_row_low_while_its_column_is_selected() {
    let g = Gpio::with_chip(Chip::Esp32, 0);
    let keypad =
        rsemu_dev_periph::keypad::Keypad::new(&Props::new().with("rows", 1u64).with("cols", 3u64))
            .unwrap();
    let ids = WireIdAllocator::new();
    for (col, pin) in [33, 32, 25].into_iter().enumerate() {
        let id = ids.alloc();
        let sink = keypad.sink(&format!("col{col}"), &[id]).unwrap();
        let wire = Wire::builder()
            .source(id)
            .sink(sink.sink, sink.line)
            .resolved(Pull::Up)
            .build_shared();
        g.connect(&format!("out{pin}"), WireSource::new(Arc::clone(&wire), id))
            .unwrap();
        wire.refresh();
    }
    let id = ids.alloc();
    let row = g.sink("in21", &[id]).unwrap();
    let wire = Wire::builder()
        .source(id)
        .sink(row.sink, row.line)
        .resolved(Pull::Up)
        .build_shared();
    keypad
        .connect("row0", WireSource::new(Arc::clone(&wire), id))
        .unwrap();
    wire.refresh();
    g.announce("");
    keypad.announce("");
    keypad.keys().set(2, true);
    let pressed = || g.peek(IN) & (1 << 21) == 0;
    for (enable, bit) in [(ENABLE1, 1), (ENABLE1, 0), (ENABLE, 25)] {
        w(&g, enable + 4, 1 << bit);
        assert_eq!(pressed(), bit == 25);
        w(&g, enable + 8, 1 << bit);
        assert!(!pressed());
    }
}

#[test]
fn an_input_edge_sets_status_and_raises_the_routed_interrupt() {
    let g = Gpio::with_chip(Chip::Esp32, 0);
    let irq = Probe::new();
    let app = Probe::new();
    g.connect("irq", probe_wire(&irq)).unwrap();
    g.connect("app-irq", probe_wire(&app)).unwrap();
    let ids = WireIdAllocator::new();
    let id = ids.alloc();
    let pin = g.sink("in38", &[id]).unwrap();
    let wire = Wire::builder()
        .source(id)
        .sink(pin.sink, pin.line)
        .build_shared();
    g.announce("");
    let lay = layout(Chip::Esp32);
    // Falling edge, routed to the PRO CPU (INT_ENA bit 2).
    w(&g, lay.pin0 + 4 * 38, (2 << 7) | (0b100 << 13));
    wire.set(id, Level::High);
    assert!(!irq.high());
    wire.set(id, Level::Low);
    assert!(irq.high() && !app.high());
    assert_eq!(g.peek(STATUS1), 1 << 6);
    assert_eq!(g.peek(lay.pcpu_int1), 1 << 6);
    w(&g, STATUS1 + 8, 1 << 6);
    assert!(!irq.high());
    // A high-level type re-asserts while the level holds.
    w(&g, lay.pin0 + 4 * 38, (5 << 7) | (0b001 << 13));
    wire.set(id, Level::High);
    assert!(app.high());
    w(&g, STATUS1 + 8, 1 << 6);
    assert!(app.high(), "the level still holds");
    assert_eq!(g.peek(IN1) & (1 << 6), 1 << 6);
}

#[test]
fn a_snapshot_round_trips() {
    let g = Gpio::with_chip(Chip::Esp32S3, 0x8);
    w(&g, ENABLE + 4, 0xff);
    w(&g, OUT, 0x5a);
    let restored = Gpio::with_chip(Chip::Esp32S3, 0x8);
    let outputs = [0, 1, 8].map(|n| {
        let source = probe_wire(&Probe::new());
        restored
            .connect(&format!("out{n}"), source.clone())
            .unwrap();
        source
    });
    w(&restored, ENABLE, 1 << 8);
    snapshot_round_trip(&g, &restored, CLASS_NAME, STATE_VERSION);
    restored.after_load();
    assert_eq!(restored.peek(OUT), 0x5a);
    assert_eq!(
        outputs.map(|source| source.drive_state()),
        [Drive::Low, Drive::High, Drive::HiZ]
    );
}
