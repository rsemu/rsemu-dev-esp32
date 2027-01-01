use super::*;
use crate::testutil::{Probe, probe_wire, snapshot_round_trip};

#[test]
fn the_app_cpu_is_held_until_clocked_unstalled_and_let_out_of_reset() {
    let d = Dport::with_defaults();
    let reset = Probe::new();
    let hold = Probe::new();
    d.connect("app-reset", probe_wire(&reset)).unwrap();
    d.connect("app-hold", probe_wire(&hold)).unwrap();
    d.announce("");
    assert!(reset.high() && hold.high(), "held in reset out of power-on");
    // ESP-IDF's order: clock on, stall off, reset pulsed.
    d.regs.write(APPCPU_CTRL_D, 0x4008_1234, !0);
    d.regs.write(APPCPU_CTRL_B, 1, !0);
    d.regs.write(APPCPU_CTRL_C, 0, !0);
    assert!(hold.high());
    d.regs.write(APPCPU_CTRL_A, 1, !0);
    d.regs.write(APPCPU_CTRL_A, 0, !0);
    assert!(!reset.high() && !hold.high());
    assert_eq!(d.peek(APPCPU_CTRL_D), 0x4008_1234);
    // A stall holds it again without a reset.
    d.regs.write(APPCPU_CTRL_C, 1, !0);
    assert!(hold.high() && !reset.high());
    let fields = d.diagnostics();
    for (key, value) in [
        ("app_reset", "false"),
        ("app_hold", "true"),
        ("app_clock", "true"),
        ("app_stall", "true"),
        ("app_boot_addr", "0x40081234"),
    ] {
        assert!(fields.contains(&rsemu_core::Diagnostic::new(key, value)));
    }
    d.regs.write(APPCPU_CTRL_C, 0, !0);
    assert!(
        d.diagnostics()
            .contains(&rsemu_core::Diagnostic::new("app_hold", false))
    );
}

#[test]
fn a_cross_core_interrupt_is_source_24_through_the_matrix() {
    let d = Dport::with_defaults();
    let app = Probe::new();
    d.connect("app-int2", probe_wire(&app)).unwrap();
    d.regs.write(APP_MAP + 4 * 25, 2, !0);
    d.regs.write(FROM_CPU_0 + 4, 1, !0);
    assert!(app.high());
    assert_eq!(d.peek(APP_STATUS), 1 << 25);
    assert_eq!(d.peek(PRO_STATUS), 1 << 25, "both see the level");
    d.regs.write(FROM_CPU_0 + 4, 0, !0);
    assert!(!app.high());
    assert_eq!(d.peek(PRO_MAP), 16, "maps reset to 16");
    assert_eq!(d.peek(MAP_END - 4), 16);
}

#[test]
fn a_flush_is_done_as_soon_as_it_is_asked_for() {
    let d = Dport::with_defaults();
    assert_eq!(d.peek(PRO_CACHE_CTRL) & 0x30, 0x30);
    d.regs.write(PRO_CACHE_CTRL, 0, !0);
    assert_eq!(d.peek(PRO_CACHE_CTRL) & 0x30, 0);
    d.regs.write(PRO_CACHE_CTRL, CACHE_FLUSH_ENA | 8, !0);
    assert_eq!(d.peek(PRO_CACHE_CTRL), 0x38);
    assert_eq!(d.peek(DATE), 0x0160_5190);
    assert_eq!(d.peek(0x504 + 4 * 7), 7, "IMMU table resets to identity");
}

#[test]
fn a_snapshot_round_trips() {
    let d = Dport::with_defaults();
    d.regs.write(APPCPU_CTRL_B, 1, !0);
    d.regs.write(PRO_MAP + 4 * 34, 5, !0);
    d.regs.write(0x0c0, 0x1234, 0xffff);
    let restored = Dport::with_defaults();
    snapshot_round_trip(&d, &restored, CLASS_NAME, STATE_VERSION);
    assert_eq!(restored.matrix().map(0, 34), 5);
    assert_eq!(restored.peek(APPCPU_CTRL_B), 1);
}

#[test]
fn old_snapshots_start_without_a_pending_flash_program() {
    use rsemu_core::machine::Catalog;
    use rsemu_core::state::{MachineShape, StateReader, StateWriter};

    let d = Dport::with_defaults();
    d.regs.write(APPCPU_CTRL_D, 0x4008_1234, !0);
    let mut shape = MachineShape::new();
    shape.add_device("d", CLASS_NAME).unwrap();
    let mut w = StateWriter::new(shape);
    {
        let mut chunk = w.chunk("d", CLASS_NAME, 1).unwrap();
        let words = d.regs.words.lock().clone();
        chunk.write_seq_len(words.len() as u64).unwrap();
        for word in words {
            chunk.write_u32(word).unwrap();
        }
        d.regs.matrix.save(&mut chunk).unwrap();
    }
    let mut catalog = Catalog::new();
    crate::register(&mut catalog).unwrap();
    let bytes = w.to_vec().unwrap();
    let reader = StateReader::new(&bytes).unwrap();
    let migrated = reader
        .load("d", CLASS_NAME, STATE_VERSION, catalog.migrations())
        .unwrap();
    let restored = Dport::with_defaults();
    restored.load(&mut migrated.reader()).unwrap();
    assert_eq!(restored.peek(APPCPU_CTRL_D), 0x4008_1234);
    assert_eq!(restored.regs.crypt.read(0x28, false), 0);
}

#[test]
fn releases_capture_the_address_once_per_falling_hold_edge() {
    use rsemu_core::Diagnostic;
    let d = Dport::with_defaults();
    let releases = |count| {
        d.diagnostics()
            .contains(&Diagnostic::new("app_releases", count))
    };
    assert!(releases(0));
    d.regs.write(APPCPU_CTRL_B, 1, !0);
    d.regs.write(APPCPU_CTRL_C, 0, !0);
    d.regs.write(APPCPU_CTRL_D, 0x4008_1234, !0);
    d.regs.write(APPCPU_CTRL_A, 0, !1);
    assert!(releases(0), "reset bit masked");
    d.regs.write(APPCPU_CTRL_A, 0, 1);
    d.regs.write(APPCPU_CTRL_A, 0, 1);
    d.regs.write(APPCPU_CTRL_D, 0, !0);
    assert!(releases(1));
    assert!(
        d.diagnostics()
            .contains(&Diagnostic::new("last_release_addr", "0x40081234"))
    );
    d.regs.write(APPCPU_CTRL_C, 1, !0);
    d.regs.write(APPCPU_CTRL_C, 0, !0);
    assert!(releases(2));
    assert!(
        d.diagnostics()
            .contains(&Diagnostic::new("last_release_addr", "0x00000000"))
    );
    let fresh = Dport::with_defaults();
    snapshot_round_trip(&d, &fresh, CLASS_NAME, STATE_VERSION);
    assert!(
        fresh
            .diagnostics()
            .contains(&Diagnostic::new("app_releases", 0))
    );
    d.reset(ResetKind::Cold);
    assert!(releases(2));
}
