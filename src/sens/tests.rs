use super::*;
use crate::testutil::snapshot_round_trip;
use alloc::vec;
use rsemu_core::props::Value;
use rsemu_core::space::MemAttrs;

fn samples() -> Sens {
    let props = Props::new()
        .with(
            "adc1-raw",
            Value::List(vec![Value::Uint(123), Value::Uint(4095)]),
        )
        .with("adc2-raw", Value::List(vec![Value::Uint(456)]));
    Sens::new(&props).unwrap()
}

#[test]
fn software_start_latches_the_selected_channel_until_the_next_conversion() {
    let sens = samples();
    let [adc1, adc2] = CTRL2;
    let ch0 = START_FORCE | EN_PAD_FORCE | (1 << 19);
    let ch1 = START_FORCE | EN_PAD_FORCE | (1 << 20);
    // DONE and DATA cannot be supplied by software. With START_FORCE
    // clear the ULP owns START and no software conversion runs.
    sens.regs.write(adc1, START | DATA | DONE, !0);
    assert_eq!(sens.peek(adc1), START);
    sens.regs.write(adc1, ch0, !0);
    sens.regs.write(adc1, START, START);
    assert_eq!(sens.peek(adc1), ch0 | START | DONE | 123);
    assert_eq!(sens.peek(adc2), 0);
    sens.regs.write(adc2, ch0 | START, !0);
    assert_eq!(sens.peek(adc2), ch0 | START | DONE | 456);
    sens.regs.write(adc1, ch1 | START | DATA, !0);
    assert_eq!(sens.peek(adc1), ch1 | START | DONE | 123);
    sens.regs.write(adc1, ch1, !0);
    assert_eq!(sens.peek(adc1), ch1 | 123);
    sens.regs.write(adc1, ch1 | START, !0);
    assert_eq!(sens.peek(adc1), ch1 | START | DONE | 4095);
}

#[test]
fn partial_writes_preserve_control_bits_and_snapshots_preserve_results() {
    let sens = samples();
    let window = Window::new(Arc::clone(&sens.regs));
    let reg = CTRL2[1];
    let addr = u64::from(reg);
    window.write(addr + 3, &[0x80], MemAttrs::DEFAULT).unwrap();
    window.write(addr + 2, &[0x0e], MemAttrs::DEFAULT).unwrap();
    window
        .write(addr, &[0xff, 0xff], MemAttrs::DEFAULT)
        .unwrap();
    assert_eq!(sens.peek(reg), 0x800f_0000 | 456);
    sens.regs.write(0x3fc, 0x0123_4567, !0);
    let restored = samples();
    snapshot_round_trip(&sens, &restored, CLASS_NAME, STATE_VERSION);
    assert_eq!(restored.peek(reg), sens.peek(reg));
    assert_eq!(restored.peek(0x3fc), 0x0123_4567);
    restored.reset(ResetKind::Cold);
    assert_eq!(restored.peek(reg), 0);
    assert_eq!(restored.peek(0x3fc), 0);
}

#[test]
fn a_board_can_supply_ten_twelve_bit_results_per_unit() {
    for name in ["adc1-raw", "adc2-raw"] {
        let props = Props::new().with(name, Value::List(vec![Value::Uint(42); 10]));
        let sens = Sens::new(&props).unwrap();
        let reg = if name == "adc1-raw" {
            CTRL2[0]
        } else {
            CTRL2[1]
        };
        for (pad, sample) in [(1 << 9, 42), (1 << 10, 0), (3, 0), (0, 0)] {
            sens.regs.write(reg, 0, !0);
            let control = EN_PAD_FORCE | (pad << 19) | START_FORCE | START;
            sens.regs.write(reg, control, !0);
            assert_eq!(sens.peek(reg), control | DONE | sample);
        }
        for invalid in [vec![Value::Uint(4096)], vec![Value::Uint(0); 11]] {
            assert!(Sens::new(&Props::new().with(name, Value::List(invalid))).is_err());
        }
    }
}
