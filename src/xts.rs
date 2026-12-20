//! ESP32-S3 external memory encryption, XTS-AES-128.
//!
//! Sources: Espressif ESP32-S3 TRM v1.8 §§23.4–23.7, Espressif's ESP-IDF
//! v5.5 (8c750b08, Apache-2.0) S3 `hwcrypto_reg.h`, `system_reg.h` and
//! `spi_flash_encrypted_ll.h`. The tests use Espressif's published
//! XTS-AES-128 interoperability vectors. The algorithm is IEEE 1619-2007
//! as implemented by purecrypto.
//!
//! This device shares a machine-local link with the virtual eFuse controller,
//! SYSTEM, SPI1, the cache and boot. Only the S3's synthetic KEY0 with
//! purpose XTS_AES_128_KEY is provisioned. It takes no external keys.
//! The model's seed and snapshots are reproducible test data.
//!
//! Encryption is synchronous. TRIGGER finishes at state 2 only once a
//! ciphertext is available. RELEASE grants SPI1 access to that result
//! (state 3), and DESTROY clears it. An invalid or disabled request has
//! no result. Only a matching flash page program may use a released line.

use super::{Block, Window, merge};
use ::core::fmt;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use purecrypto::cipher::Aes128Xts;
use rsemu_core::device::{Device, DeviceClass, RealizeCtx, ResetKind};
use rsemu_core::error::{BusError, Error, Result};
use rsemu_core::hosts::HostKind;
use rsemu_core::machine::realize::Instance;
use rsemu_core::machine::validate::ClassSchema;
use rsemu_core::props::Props;
use rsemu_core::space::{MemResult, RamStore, Region, RegionRef};
use rsemu_core::state::{ChunkReader, ChunkWriter, Sink, Source};
use rsemu_core::sync::{AtomicBool, LockRank, Mutex, Ordering};

/// The S3's manual encryption peripheral.
pub const CLASS_NAME: &str = "esp32s3.xts";
const UNIT: usize = 128;
const SIZE: u32 = 0x40;
const DESTINATION: u32 = 0x44;
const ADDRESS: u32 = 0x48;
const TRIGGER: u32 = 0x4c;
const RELEASE: u32 = 0x50;
const DESTROY: u32 = 0x54;
const STATE: u32 = 0x58;
const DATE: u32 = 0x5c;

// TRM §23.4.3. The data unit number is the aligned physical byte
// address with the memory type above it. The peripheral presents the
// high byte of the 1024-bit unit first. Espressif's known-answer test
// checks both the unit order and the address convention.
fn transform(
    cipher: &Aes128Xts,
    ram: bool,
    address: u64,
    unit: &mut [u8; UNIT],
    encrypt: bool,
) -> MemResult {
    if address >= 1 << 30 {
        return Err(BusError::BadAccess);
    }
    let tweak = (u128::from(ram) << 30) | u128::from(address & !127);
    unit.reverse();
    let result = if encrypt {
        cipher.encrypt_sector_checked(tweak, unit)
    } else {
        cipher.decrypt_sector_checked(tweak, unit)
    };
    unit.reverse();
    result.map_err(|_| BusError::BadAccess)
}

struct Line {
    address: u32,
    len: usize,
    bytes: [u8; 64],
    released: bool,
}

struct Registers {
    plain: [u32; 16],
    size: u32,
    destination: u32,
    address: u32,
    result: Option<Line>,
    date: u32,
}

impl Default for Registers {
    fn default() -> Self {
        Self {
            plain: [0; 16],
            size: 0,
            destination: 0,
            address: 0,
            result: None,
            date: 0x2020_0111,
        }
    }
}

impl Registers {
    fn calculate(&self, cipher: &Aes128Xts) -> Option<Line> {
        if self.destination != 0 || self.size > 2 {
            return None;
        }
        let address = self.address;
        let len = 16usize << self.size;
        if !(address as usize).is_multiple_of(len) {
            return None;
        }
        // TRM §23.4.4. Register storage wraps at 64 bytes, while a
        // data unit spans 128. Each line occupies its physical position.
        let mut unit = [0; UNIT];
        let at = address as usize % UNIT;
        let first = (at % 64) / 4;
        for i in 0..len / 4 {
            unit[at + i * 4..at + (i + 1) * 4]
                .copy_from_slice(&self.plain[first + i].to_le_bytes());
        }
        transform(cipher, false, address.into(), &mut unit, true).ok()?;
        let mut bytes = [0; 64];
        bytes[..len].copy_from_slice(&unit[at..at + len]);
        Some(Line {
            address,
            len,
            bytes,
            released: false,
        })
    }
}

/// The chip's private XTS connection. The schedule is provisioned once by
/// the virtual eFuse controller. It is never exposed through registers,
/// Debug or the XTS snapshot chunk.
pub(crate) struct Link {
    active: AtomicBool,
    manual: AtomicBool,
    cipher: Mutex<Option<Arc<Aes128Xts>>>,
    regs: Mutex<Registers>,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XtsLink")
            .field("active", &self.active())
            .finish_non_exhaustive()
    }
}

impl Default for Link {
    fn default() -> Self {
        Self {
            active: AtomicBool::new(false),
            manual: AtomicBool::new(false),
            cipher: Mutex::new(None),
            regs: Mutex::with_rank(LockRank::DEVICE, Registers::default()),
        }
    }
}

impl Link {
    pub(crate) fn attach(props: &Props) -> Result<Arc<Self>> {
        props.machine_host(HostKind::rendezvous("esp32s3-xts"), "xts", Self::default)
    }

    pub(crate) fn provision(&self, key: &[u8; 32]) -> Result<()> {
        let cipher = Aes128Xts::new_from_key_bytes(key).map_err(|_| Error::Config {
            at: String::from(CLASS_NAME),
            message: String::from("invalid synthetic XTS key"),
        })?;
        let mut held = self.cipher.lock();
        if held.is_some() {
            return Err(Error::Config {
                at: String::from(CLASS_NAME),
                message: String::from("two XTS key providers on one chip"),
            });
        }
        *held = Some(Arc::new(cipher));
        self.active.store(true, Ordering::Release);
        Ok(())
    }

    pub(crate) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(crate) fn enable_manual(&self, enabled: bool) {
        self.manual.store(enabled, Ordering::Release);
    }

    // A flash program while manual encryption is requested must have
    // the matching released line. Failure suppresses the whole frame.
    pub(crate) fn program(&self, address: u32, data: &mut [u8]) -> bool {
        let regs = self.regs.lock();
        let enabled = self.manual.load(Ordering::Acquire);
        match &regs.result {
            None => !enabled,
            Some(line)
                if enabled
                    && line.released
                    && line.address == address
                    && line.len == data.len() =>
            {
                data.copy_from_slice(&line.bytes[..line.len]);
                true
            }
            Some(_) => false,
        }
    }

    /// Read an arbitrary range through the cache or the boot loader. RAM
    /// uses a different address domain from flash (TRM §23.4.3).
    pub(crate) fn read(
        &self,
        store: &RamStore,
        ram: bool,
        mut offset: u64,
        mut out: &mut [u8],
    ) -> MemResult {
        let held = self.cipher.lock();
        let cipher = held.as_ref().ok_or(BusError::BadAccess)?;
        while !out.is_empty() {
            let base = offset & !127;
            let at = (offset - base) as usize;
            let n = out.len().min(UNIT - at);
            let mut unit = [0; UNIT];
            store.read_at(base, &mut unit)?;
            transform(cipher, ram, base, &mut unit, false)?;
            out[..n].copy_from_slice(&unit[at..at + n]);
            offset += n as u64;
            out = &mut out[n..];
        }
        Ok(())
    }

    /// Serialize partial RAM updates so the two CPUs cannot overwrite one
    /// another's bytes in a data unit. The flash window is read-only.
    pub(crate) fn write_ram(
        &self,
        store: &RamStore,
        mut offset: u64,
        mut data: &[u8],
    ) -> MemResult {
        let held = self.cipher.lock();
        let cipher = held.as_ref().ok_or(BusError::BadAccess)?;
        while !data.is_empty() {
            let base = offset & !127;
            let at = (offset - base) as usize;
            let n = data.len().min(UNIT - at);
            let mut unit = [0; UNIT];
            if n != UNIT {
                store.read_at(base, &mut unit)?;
                transform(cipher, true, base, &mut unit, false)?;
            }
            unit[at..at + n].copy_from_slice(&data[..n]);
            transform(cipher, true, base, &mut unit, true)?;
            store.write_at(base, &unit)?;
            offset += n as u64;
            data = &data[n..];
        }
        Ok(())
    }
}

impl Block for Link {
    fn read(&self, offset: u32, _debug: bool) -> u32 {
        let regs = self.regs.lock();
        match offset {
            0..SIZE => regs.plain[(offset / 4) as usize],
            SIZE => regs.size,
            DESTINATION => regs.destination,
            ADDRESS => regs.address,
            DATE => regs.date,
            STATE => regs
                .result
                .as_ref()
                .map_or(0, |line| if line.released { 3 } else { 2 }),
            _ => 0,
        }
    }

    fn write(&self, offset: u32, value: u32, mask: u32) {
        let mut regs = self.regs.lock();
        let set = value & mask & 1 != 0;
        match offset {
            0..SIZE => {
                let word = &mut regs.plain[(offset / 4) as usize];
                *word = merge(*word, value, mask);
            }
            SIZE => regs.size = merge(regs.size, value, mask) & 3,
            DESTINATION => regs.destination = merge(regs.destination, value, mask) & 1,
            ADDRESS => regs.address = merge(regs.address, value, mask) & 0x3fff_ffff,
            TRIGGER if set && regs.result.is_none() && self.manual.load(Ordering::Acquire) => {
                let cipher = self.cipher.lock().clone();
                regs.result = cipher.as_ref().and_then(|cipher| regs.calculate(cipher));
            }
            RELEASE if set && self.manual.load(Ordering::Acquire) => {
                if let Some(result) = &mut regs.result {
                    result.released = true;
                }
            }
            DATE => regs.date = merge(regs.date, value, mask) & 0x3fff_ffff,
            DESTROY if set => regs.result = None,
            _ => {}
        }
    }
}

/// ESP32-S3 manual external flash encryption registers.
#[derive(Debug)]
pub struct Xts {
    link: Arc<Link>,
    region: RegionRef,
}

impl Xts {
    /// Connect to the machine's private S3 memory encryption link.
    ///
    /// # Errors
    ///
    /// Returns a configuration error for unknown properties or a conflicting link.
    pub fn new(props: &Props) -> Result<Self> {
        props.reader().finish()?;
        let link = Link::attach(props)?;
        let region = Arc::new(Region::io(
            CLASS_NAME,
            0x60,
            Arc::new(Window::new(link.clone())),
        ));
        Ok(Self { link, region })
    }
}

impl Device for Xts {
    fn class(&self) -> &'static DeviceClass {
        &CLASS
    }
    fn realize(&self, _ctx: &mut RealizeCtx<'_>) -> Result<()> {
        Ok(())
    }
    fn reset(&self, _kind: ResetKind) {
        *self.link.regs.lock() = Registers::default();
    }
    fn region(&self, name: &str) -> Option<RegionRef> {
        matches!(name, "" | "regs").then(|| self.region.clone())
    }

    fn save(&self, w: &mut ChunkWriter<'_>) -> Result<()> {
        let regs = self.link.regs.lock();
        for word in regs.plain {
            w.write_u32(word)?;
        }
        w.write_u32(regs.size)?;
        w.write_u32(regs.destination)?;
        w.write_u32(regs.address)?;
        w.write_u32(regs.date)?;
        w.write_bool(regs.result.is_some())?;
        if let Some(line) = &regs.result {
            w.write_u32(line.address)?;
            w.write_bytes(&line.bytes[..line.len])?;
            w.write_bool(line.released)?;
        }
        Ok(())
    }

    fn load(&self, r: &mut ChunkReader<'_>) -> Result<()> {
        let mut regs = Registers::default();
        for word in &mut regs.plain {
            *word = r.read_u32()?;
        }
        regs.size = r.read_u32()?;
        regs.destination = r.read_u32()?;
        regs.address = r.read_u32()?;
        regs.date = r.read_u32()?;
        if r.read_bool()? {
            let address = r.read_u32()?;
            let data = r.read_bytes()?;
            let len = data.len();
            if !self.link.active()
                || !matches!(len, 16 | 32 | 64)
                || !address.is_multiple_of(len as u32)
                || address >= 1 << 30
            {
                return Err(Error::State(String::from("invalid S3 XTS line")));
            }
            let mut bytes = [0; 64];
            bytes[..len].copy_from_slice(data);
            regs.result = Some(Line {
                address,
                len,
                bytes,
                released: r.read_bool()?,
            });
        }
        if regs.size > 3
            || regs.destination > 1
            || regs.address >= 1 << 30
            || regs.date >= 1 << 30
            || r.remaining() != 0
        {
            return Err(Error::State(String::from("invalid S3 XTS registers")));
        }
        *self.link.regs.lock() = regs;
        Ok(())
    }
}

impl Instance for Xts {}

/// The S3 external encryption class.
pub static CLASS: DeviceClass = DeviceClass {
    name: CLASS_NAME,
    version: 1,
    summary: "ESP32-S3 manual XTS-AES flash encryption",
    properties: &[],
    construct: |props| Ok(Box::new(Xts::new(props)?)),
};

pub(crate) fn register(registry: &mut rsemu_core::Registry) -> Result<()> {
    registry.add(&CLASS)
}
pub(crate) fn bind(bindings: &mut rsemu_core::machine::Bindings) -> Result<()> {
    bindings.bind(CLASS_NAME, |props| Ok(Arc::new(Xts::new(props)?)))
}
pub(crate) fn schema() -> ClassSchema {
    ClassSchema::new(CLASS_NAME).region("").region("regs")
}

#[cfg(test)]
mod tests;
