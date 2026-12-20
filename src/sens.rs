//! ESP32-S3 SENS at `0x6000_8800`. The RTC controller of each SAR ADC
//! performs software-triggered single conversions. The rest of SENS is
//! register storage, including the touch controller.
//!
//! Espressif ESP32-S3 TRM v1.8, chapter 39, registers 39.11 and 39.15
//! (`SENS_SAR_MEAS1_CTRL2`, `SENS_SAR_MEAS2_CTRL2`). `START_FORCE` gives
//! software control of `START`. On a start the selected channel is sampled
//! immediately and `DONE` is set. Lowering `START` clears `DONE`. The
//! result stays latched until another conversion.
//!
//! The ESP-IDF programming guide for ESP32-S3, "Analog to Digital Converter",
//! gives ten channels per unit and 12-bit single-read results. The optional
//! `adc1-raw` and `adc2-raw` lists are indexed by channel. Unspecified
//! channels, the ULP pad selection and invalid pad masks give zero.
//! Conversion time, analog calibration, attenuation, ULP operation and
//! the separate APB ADC controller are outside this model.

use ::core::fmt;
use alloc::boxed::Box;
use alloc::format;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{Block, Window, merge};
use rsemu_core::device::{Device, DeviceClass, PropertySpec, RealizeCtx, ResetKind};
use rsemu_core::error::{Error, Result};
use rsemu_core::machine::Instance;
use rsemu_core::props::{Props, ValueKind};
use rsemu_core::space::{MemOps, Region, RegionRef};
use rsemu_core::state::{ChunkReader, ChunkWriter, Sink, Source};
use rsemu_core::sync::{LockRank, Mutex};

/// The class name.
pub const CLASS_NAME: &str = "esp32s3.sens";

const STATE_VERSION: u32 = 1;

/// The SENS register window.
pub const WINDOW_LEN: u64 = 0x400;
const WORDS: usize = (WINDOW_LEN / 4) as usize;

const CTRL2: [u32; 2] = [0x0c, 0x30];
const DATA: u32 = 0xffff;
const DONE: u32 = 1 << 16;
const START: u32 = 1 << 17;
const START_FORCE: u32 = 1 << 18;
const EN_PAD: u32 = 0xfff << 19;
const EN_PAD_FORCE: u32 = 1 << 31;
const CHANNELS: usize = 10;

struct Regs {
    words: Mutex<Vec<u32>>,
    samples: [[u16; CHANNELS]; 2],
}

impl fmt::Debug for Regs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Regs").finish_non_exhaustive()
    }
}

impl Regs {
    fn sample(&self, unit: usize, ctrl: u32) -> u32 {
        let pads = (ctrl & EN_PAD) >> 19;
        if ctrl & EN_PAD_FORCE == 0 || !pads.is_power_of_two() {
            return 0;
        }
        let channel = pads.trailing_zeros() as usize;
        u32::from(self.samples[unit].get(channel).copied().unwrap_or(0))
    }
}

impl Block for Regs {
    fn read(&self, offset: u32, _debug: bool) -> u32 {
        self.words.lock()[(offset / 4) as usize]
    }

    fn write(&self, offset: u32, value: u32, mask: u32) {
        let mut words = self.words.lock();
        let slot = &mut words[(offset / 4) as usize];
        let Some(unit) = CTRL2.iter().position(|&reg| reg == offset) else {
            *slot = merge(*slot, value, mask);
            return;
        };
        let mut ctrl = merge(*slot, value, mask & !(DATA | DONE));
        if ctrl & START == 0 {
            ctrl &= !DONE;
        } else if *slot & START == 0 && ctrl & START_FORCE != 0 {
            ctrl = (ctrl & !DATA) | self.sample(unit, ctrl) | DONE;
        }
        *slot = ctrl;
    }
}

/// The ESP32-S3 sensor register block.
pub struct Sens {
    regs: Arc<Regs>,
    region: RegionRef,
}

impl fmt::Debug for Sens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sens").finish_non_exhaustive()
    }
}

impl Sens {
    /// Build the SENS block with fixed raw readings for the two ADCs.
    ///
    /// # Errors
    ///
    /// Unknown properties, more than ten channels per ADC or a reading
    /// outside the 12-bit range.
    pub fn new(props: &Props) -> Result<Sens> {
        let mut r = props.reader();
        let mut samples = [[0; CHANNELS]; 2];
        for (unit, name) in ["adc1-raw", "adc2-raw"].into_iter().enumerate() {
            let Some(items) = r.optional_list(name)? else {
                continue;
            };
            if items.len() > CHANNELS {
                return Err(Error::Property(format!(
                    "`{name}` takes at most {CHANNELS} channels"
                )));
            }
            for (channel, item) in items.iter().enumerate() {
                let raw = item.to_uint(name)?;
                if raw > 4095 {
                    return Err(Error::Property(format!(
                        "`{name}` channel {channel} exceeds 4095"
                    )));
                }
                samples[unit][channel] = raw as u16;
            }
        }
        r.finish()?;
        let regs = Arc::new(Regs {
            words: Mutex::with_rank(LockRank::DEVICE, alloc::vec![0; WORDS]),
            samples,
        });
        let region: RegionRef = Arc::new(Region::io(
            CLASS_NAME,
            WINDOW_LEN,
            Arc::new(Window::new(Arc::clone(&regs))) as Arc<dyn MemOps>,
        ));
        Ok(Sens { regs, region })
    }

    /// A register as a debugger reads it.
    #[must_use]
    pub fn peek(&self, offset: u32) -> u32 {
        self.regs.read(offset & !3, true)
    }
}

/// The `esp32s3.sens` class.
pub static CLASS: DeviceClass = DeviceClass {
    name: CLASS_NAME,
    version: STATE_VERSION,
    summary: "ESP32-S3 SENS with software-triggered RTC SAR ADC1 and ADC2 conversions",
    properties: &[
        PropertySpec {
            name: "adc1-raw",
            kind: ValueKind::List,
            required: false,
            summary: "ADC1 raw samples by channel, 0 to 4095, default zero",
        },
        PropertySpec {
            name: "adc2-raw",
            kind: ValueKind::List,
            required: false,
            summary: "ADC2 raw samples by channel, 0 to 4095, default zero",
        },
    ],
    construct: |props| Ok(Box::new(Sens::new(props)?)),
};

impl Device for Sens {
    fn class(&self) -> &'static DeviceClass {
        &CLASS
    }

    fn realize(&self, _ctx: &mut RealizeCtx<'_>) -> Result<()> {
        Ok(())
    }

    fn reset(&self, _kind: ResetKind) {
        self.regs.words.lock().fill(0);
    }

    fn region(&self, name: &str) -> Option<RegionRef> {
        matches!(name, "" | "regs").then(|| Arc::clone(&self.region))
    }

    fn save(&self, w: &mut ChunkWriter<'_>) -> Result<()> {
        for v in self.regs.words.lock().iter() {
            w.write_u32(*v)?;
        }
        Ok(())
    }

    fn load(&self, r: &mut ChunkReader<'_>) -> Result<()> {
        let mut words = alloc::vec![0u32; WORDS];
        for v in &mut words {
            *v = r.read_u32()?;
        }
        *self.regs.words.lock() = words;
        Ok(())
    }
}

impl Instance for Sens {}

/// Add [`CLASS`] to a registry.
///
/// # Errors
///
/// If something already claimed the name.
pub fn register(registry: &mut rsemu_core::Registry) -> Result<()> {
    registry.add(&CLASS)
}

/// Bind [`CLASS`] into the machine graph.
///
/// # Errors
///
/// If the class is already bound.
pub fn bind(bindings: &mut rsemu_core::machine::Bindings) -> Result<()> {
    bindings.bind(CLASS_NAME, |props| Ok(Arc::new(Sens::new(props)?)))
}

/// The validator's view of this class.
#[must_use]
pub fn schema() -> rsemu_core::machine::validate::ClassSchema {
    use rsemu_core::machine::validate::{ClassSchema, PropSchema};
    ClassSchema::new(CLASS_NAME)
        .prop(PropSchema::new("adc1-raw", ValueKind::List))
        .prop(PropSchema::new("adc2-raw", ValueKind::List))
        .region("")
        .region("regs")
}

#[cfg(test)]
mod tests;
