use super::*;
use crate::testutil::{Probe, probe_wire, snapshot_round_trip};

fn rtc(chip: Chip) -> RtcCntl {
    let r = RtcCntl::build(chip, Arc::new(ResetCause::default()));
    r.announce("");
    r
}

fn w(r: &RtcCntl, off: u32, v: u32) {
    Regs(Arc::clone(&r.shared)).write(off, v, !0);
}

#[test]
fn reset_reasons_come_from_the_shared_record() {
    let r = rtc(Chip::Esp32);
    assert_eq!(r.peek(0x34) & 0xfff, 0x41, "power-on on both cores");
    r.shared.cause.set(1, 0x0c);
    assert_eq!((r.peek(0x34) >> 6) & 0x3f, 0x0c);
    assert_eq!(
        r.peek(0x34) & 0x3000,
        0x3000,
        "the vector selects reset to 1"
    );
}

#[test]
fn a_software_cpu_reset_pulses_the_core_and_records_why() {
    let r = rtc(Chip::Esp32S3);
    let app = Probe::new();
    r.connect("app-reset", probe_wire(&app)).unwrap();
    w(&r, OPTIONS0, SW_APPCPU_RST);
    assert_eq!(app.rises(), 1);
    assert!(!app.high());
    assert_eq!(r.shared.cause.get(1), 0x0c);
    assert_eq!(r.peek(OPTIONS0) & SW_APPCPU_RST, 0);
}

#[test]
fn the_timer_latches_the_slow_clock() {
    let r = rtc(Chip::Esp32);
    r.advance_to(150_000);
    w(&r, TIME_UPDATE, TIME_UPDATE_BIT);
    assert_eq!(r.peek(TIME_LO), 150_000);
    assert_ne!(r.peek(TIME_UPDATE) & TIME_VALID, 0);
}

#[test]
fn the_watchdog_interrupts_and_a_stall_holds_a_core() {
    let r = rtc(Chip::Esp32);
    let irq = Probe::new();
    let stall = Probe::new();
    r.connect("irq", probe_wire(&irq)).unwrap();
    r.connect("app-stall", probe_wire(&stall)).unwrap();
    w(&r, 0x3c, INT_WDT);
    w(&r, 0x90, 300);
    w(&r, 0x8c, (1 << 31) | (1 << 28));
    r.advance_to(299);
    assert!(!irq.high());
    r.advance_to(300);
    assert!(irq.high());
    w(&r, 0xac, 0x21 << 20);
    w(&r, OPTIONS0, 2);
    assert!(stall.high());
    assert!(
        r.diagnostics()
            .contains(&rsemu_core::Diagnostic::new("app_stall", true))
    );
    w(&r, OPTIONS0, 0);
    assert!(!stall.high());
    assert!(
        r.diagnostics()
            .contains(&rsemu_core::Diagnostic::new("app_stall", false))
    );
    // Locked, the watchdog takes no writes.
    w(&r, 0xa4, 0);
    w(&r, 0x8c, 0);
    assert_ne!(r.peek(0x8c) & (1 << 31), 0);
}

#[test]
fn a_warm_reset_keeps_the_retention_registers_and_a_cold_one_clears_them() {
    let r = rtc(Chip::Esp32);
    w(&r, 0x4c, 0xdead_beef);
    r.reset(ResetKind::Warm);
    assert_eq!(r.peek(0x4c), 0xdead_beef);
    r.reset(ResetKind::Cold);
    assert_eq!(r.peek(0x4c), 0);
}

#[test]
fn a_sleep_request_wakes_at_once() {
    let r = rtc(Chip::Esp32S3);
    w(&r, STATE0, SLEEP_EN);
    assert_eq!(r.peek(STATE0) & SLEEP_EN, 0);
    assert_eq!(r.peek(0x44) & INT_SLP_WAKEUP, INT_SLP_WAKEUP);
}

#[test]
fn a_snapshot_round_trips() {
    let r = rtc(Chip::Esp32);
    w(&r, 0xb4, 7);
    w(&r, 0x8c, 1 << 31);
    r.advance_to(1000);
    let restored = rtc(Chip::Esp32);
    snapshot_round_trip(&r, &restored, CLASS_NAME, STATE_VERSION);
    assert_eq!(restored.peek(0xb4), 7);
}

#[test]
fn reset_requests_survive_sampling_without_replaying_on_restore() {
    use rsemu_core::Diagnostic;

    for chip in [Chip::Esp32, Chip::Esp32S3] {
        let r = rtc(chip);
        let regs = Regs(Arc::clone(&r.shared));
        regs.write(OPTIONS0, SW_PROCPU_RST | SW_APPCPU_RST, SW_APPCPU_RST);
        w(&r, OPTIONS0, SW_PROCPU_RST | SW_APPCPU_RST);
        w(&r, OPTIONS0, SW_SYS_RST);
        r.reset(ResetKind::Warm);
        let sample = r.diagnostics();
        assert_eq!(sample, r.diagnostics());
        for (field, n) in [
            ("sw_pro_resets", 1),
            ("sw_app_resets", 2),
            ("sw_system_resets", 1),
            ("wdt_system_resets", 0),
        ] {
            assert!(sample.contains(&Diagnostic::new(field, n)), "{sample:?}");
        }
        let restored = rtc(chip);
        w(&restored, OPTIONS0, SW_PROCPU_RST);
        w(&restored, OPTIONS0, SW_PROCPU_RST);
        snapshot_round_trip(&r, &restored, CLASS_NAME, STATE_VERSION);
        let fields = restored.diagnostics();
        assert!(fields.contains(&Diagnostic::new("sw_pro_resets", 2)));
        assert!(fields.contains(&Diagnostic::new("sw_app_resets", 0)));
    }
}

#[test]
fn watchdog_requests_are_distinct_from_software_requests() {
    use rsemu_core::Diagnostic;
    for chip in [Chip::Esp32, Chip::Esp32S3] {
        let r = rtc(chip);
        let cfg = layout(chip).wdtconfig0;
        w(&r, cfg + 0x18, WDT_KEY);
        w(&r, cfg + 4, 10);
        w(&r, cfg + 8, 20);
        // Stage zero resets PRO only. Stage one requests a system reset.
        w(&r, cfg, (1 << 31) | (2 << 28) | (3 << 25) | (1 << 9));
        r.advance_to(10);
        let first = r.diagnostics();
        assert!(first.contains(&Diagnostic::new("wdt_pro_resets", 1)));
        assert!(first.contains(&Diagnostic::new("wdt_app_resets", 0)));
        assert!(first.contains(&Diagnostic::new("wdt_system_resets", 0)));
        r.advance_to(30);
        let second = r.diagnostics();
        assert!(second.contains(&Diagnostic::new("wdt_system_resets", 1)));
        assert!(second.contains(&Diagnostic::new("sw_system_resets", 0)));
    }
}
