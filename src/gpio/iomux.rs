//! IO_MUX pad pulls. Keep the board's existing RAM as the register file
//! and snapshot owner. GPIO caches only the resulting input bias.

use super::Shared;
use crate::Chip;
use alloc::sync::Arc;
use rsemu_core::error::BusError;
use rsemu_core::space::{MemAttrs, MemOps, MemResult, RamStore};
use rsemu_core::sync::Mutex;

/// Bytes up to and including the last pad register on the S3.
const PAD_BYTES: usize = 0xc8;

// ESP32 TRM v5.9, IO_MUX register summary. Indexed by word offset.
// GPIO34..39 are input-only with no internal pull resistors on ESP32.
// Offsets 0x78 and 0x90 have no physical pad.
const ESP32_PADS: [Option<u8>; 36] = [
    None,
    None,
    None,
    None,
    None,
    None,
    None,
    Some(32),
    Some(33),
    Some(25),
    Some(26),
    Some(27),
    Some(14),
    Some(12),
    Some(13),
    Some(15),
    Some(2),
    Some(0),
    Some(4),
    Some(16),
    Some(17),
    Some(9),
    Some(10),
    Some(11),
    Some(6),
    Some(7),
    Some(8),
    Some(5),
    Some(18),
    Some(19),
    None,
    Some(21),
    Some(22),
    Some(3),
    Some(1),
    Some(23),
];

fn pulls(chip: Chip, data: &[u8; PAD_BYTES]) -> u64 {
    let mut up = 0;
    for (index, word) in data.as_chunks::<4>().0.iter().enumerate() {
        // FUN_PU (bit 8) and FUN_PD (bit 7). Floating or conflicting
        // bias falls back to the model's default low.
        if word[1] & 1 == 0 || word[0] & 0x80 != 0 {
            continue;
        }
        let pin = match chip {
            Chip::Esp32 => ESP32_PADS.get(index).copied().flatten(),
            // S3 TRM v1.8, IO_MUX_GPIOn_REG at 4 + n * 4.
            Chip::Esp32S3 if matches!(index, 1..=22 | 27..=49) => Some((index - 1) as u8),
            Chip::Esp32S3 => None,
        };
        if let Some(pin) = pin {
            up |= 1u64 << pin;
        }
    }
    up
}

#[derive(Debug)]
pub(super) struct Pads {
    pub(super) shared: Arc<Shared>,
    pub(super) ram: Mutex<Option<Arc<RamStore>>>,
}

impl Pads {
    fn store(&self) -> MemResult<Arc<RamStore>> {
        self.ram.lock().clone().ok_or(BusError::BadAccess)
    }

    pub(super) fn bias(&self) -> MemResult<u64> {
        let mut data = [0; PAD_BYTES];
        self.store()?.read_at(0, &mut data)?;
        Ok(pulls(self.shared.chip, &data))
    }
}

impl MemOps for Pads {
    fn read(&self, offset: u64, dst: &mut [u8], _: MemAttrs) -> MemResult {
        self.store()?.read_at(offset, dst)
    }

    fn write(&self, offset: u64, src: &[u8], attrs: MemAttrs) -> MemResult {
        if attrs.debug {
            return Err(BusError::BadAccess);
        }
        self.store()?.write_at(offset, src)?;
        if offset < PAD_BYTES as u64 {
            let new = self.bias()?;
            {
                let mut state = self.shared.state.lock();
                if new == state.pull_up {
                    return Ok(());
                }
                state.pull_up = new;
            }
            self.shared.refresh();
        }
        Ok(())
    }
}
