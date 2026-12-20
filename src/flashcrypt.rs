//! Classic ESP32 flash encryption. ESP32 TRM v5.9 §§17.3–17.5 and
//! ESP-IDF Programming Guide, Security / Flash Encryption / Flash
//! Encryption Algorithm. Normal SPI boot, unencoded synthetic BLOCK1,
//! FLASH_CRYPT_CONFIG = 15. No external keys or download mode.
//!
//! The eight data words and physical byte address are write-only. START
//! prepares one 32-byte line synchronously. Only SPI1 can consume it.

use super::{Block, Chip, merge};
use alloc::{boxed::Box, string::String, sync::Arc};
use core::fmt;
use rsemu_core::error::{BusError, Error, Result};
use rsemu_core::hosts::HostKind;
use rsemu_core::props::Props;
use rsemu_core::space::{MemResult, RamStore};
use rsemu_core::state::{ChunkReader, Sink, Source};
use rsemu_core::sync::{AtomicBool, LockRank, Mutex, Ordering};

const LINE: usize = 32;
const START: u32 = 0x20;
const ADDRESS: u32 = 0x24;
const DONE: u32 = 0x28;
pub(crate) const ENABLE: u32 = 1 << 8;

#[derive(Default)]
struct Registers {
    words: [u32; 8],
    address: u32,
    output: Option<[u8; LINE]>,
}

impl Registers {
    fn calculate(&mut self, key: &[u8; LINE]) {
        self.output = None;
        if self.address >= 1 << 24 || self.address & 31 != 0 {
            return;
        }
        let mut bytes = [0; LINE];
        for (dst, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(self.words) {
            *dst = word.to_le_bytes();
        }
        transform(key, self.address, &mut bytes, true);
        self.output = Some(bytes);
    }

    fn save(&self, out: &mut impl Sink) -> Result<()> {
        for word in self.words {
            out.write_u32(word)?;
        }
        out.write_u32(self.address)?;
        out.write_bool(self.output.is_some())
    }
}

// Cache only derived data. Compare the raw bytes too, so flash programming,
// remapping and snapshot restore never require a separate invalidation wire.
struct Cached {
    address: u32,
    raw: [u8; LINE],
    decoded: [u8; LINE],
}

struct Reader {
    key: [u8; LINE],
    lines: Box<[Option<Cached>]>,
}

impl Reader {
    fn read(&mut self, store: &RamStore, mut at: u64, mut out: &mut [u8]) -> MemResult {
        while !out.is_empty() {
            if at >= 1 << 24 {
                return Err(BusError::BadAccess);
            }
            let base = at as u32 & !31;
            let start = (at - u64::from(base)) as usize;
            let n = (LINE - start).min(out.len());
            let mut raw = [0; LINE];
            store.read_at(base.into(), &mut raw)?;
            let index = base as usize / LINE % self.lines.len();
            let slot = &mut self.lines[index];
            let hit = match slot {
                Some(line) if line.address == base && line.raw == raw => line,
                _ => {
                    let mut decoded = raw;
                    transform(&self.key, base, &mut decoded, false);
                    slot.insert(Cached {
                        address: base,
                        raw,
                        decoded,
                    })
                }
            };
            out[..n].copy_from_slice(&hit.decoded[start..start + n]);
            at += n as u64;
            out = &mut out[n..];
        }
        Ok(())
    }
}

pub(crate) struct Link {
    active: AtomicBool,
    manual: AtomicBool,
    regs: Mutex<Registers>,
    reader: Mutex<Option<Reader>>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            active: AtomicBool::new(false),
            manual: AtomicBool::new(false),
            // A DPORT write sets the gate under its DEVICE lock.
            regs: Mutex::with_rank(LockRank::new(LockRank::DEVICE.0 + 1), Registers::default()),
            reader: Mutex::new(None),
        }
    }
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Esp32FlashEncryption")
            .finish_non_exhaustive()
    }
}

impl Link {
    pub(crate) fn attach(props: &Props) -> Result<Arc<Self>> {
        props.machine_host(
            HostKind::rendezvous("esp32-flash-crypt"),
            "flash",
            Self::default,
        )
    }

    pub(crate) fn provision(&self, key: [u8; LINE]) -> Result<()> {
        let mut reader = self.reader.lock();
        if reader.is_some() {
            return Err(Error::Property(String::from(
                "multiple ESP32 BLOCK1 providers",
            )));
        }
        *reader = Some(Reader {
            key,
            lines: core::iter::repeat_with(|| None).take(128).collect(),
        });
        self.active.store(true, Ordering::Release);
        Ok(())
    }

    pub(crate) fn reset(&self) {
        self.manual.store(false, Ordering::Release);
        *self.regs.lock() = Registers::default();
    }

    pub(crate) fn enable(&self, config: u32) {
        let mut regs = self.regs.lock();
        let enabled = config & ENABLE != 0;
        if !enabled {
            regs.output = None;
        }
        self.manual.store(enabled, Ordering::Release);
    }

    pub(crate) fn save(&self, out: &mut impl Sink) -> Result<()> {
        self.regs.lock().save(out)
    }

    pub(crate) fn load(&self, src: &mut ChunkReader<'_>, config: u32) -> Result<()> {
        let mut regs = Registers::default();
        for word in &mut regs.words {
            *word = src.read_u32()?;
        }
        regs.address = src.read_u32()?;
        if src.read_bool()? {
            if config & ENABLE != 0
                && let Some(reader) = self.reader.lock().as_ref()
            {
                regs.calculate(&reader.key);
            }
            if regs.output.is_none() {
                return Err(Error::State(String::from(
                    "incompatible ESP32 flash program",
                )));
            }
        }
        self.manual.store(config & ENABLE != 0, Ordering::Release);
        *self.regs.lock() = regs;
        Ok(())
    }

    fn program(&self, address: u32, data: &mut [u8]) -> bool {
        if !self.manual.load(Ordering::Acquire) {
            return true;
        }
        let mut regs = self.regs.lock();
        if address != regs.address || data.len() != LINE {
            return false;
        }
        let Some(line) = regs.output.take() else {
            return false;
        };
        data.copy_from_slice(&line);
        true
    }
}

impl Block for Link {
    fn read(&self, offset: u32, _debug: bool) -> u32 {
        u32::from(offset == DONE && self.regs.lock().output.is_some())
    }

    fn write(&self, offset: u32, value: u32, mask: u32) {
        let mut regs = self.regs.lock();
        match offset {
            0..START => {
                let word = &mut regs.words[(offset / 4) as usize];
                *word = merge(*word, value, mask);
                regs.output = None;
            }
            ADDRESS => {
                regs.address = merge(regs.address, value, mask);
                regs.output = None;
            }
            START if value & mask & 1 != 0 => {
                regs.output = None;
                if self.manual.load(Ordering::Acquire)
                    && let Some(reader) = self.reader.lock().as_ref()
                {
                    regs.calculate(&reader.key);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn migrate_dport(r: &mut ChunkReader<'_>, out: &mut alloc::vec::Vec<u8>) -> Result<()> {
    out.extend_from_slice(r.take(r.remaining())?);
    Registers::default().save(out)
}

/// The two chips use different storage engines and memory domains.
#[derive(Debug, Clone, Default)]
pub(crate) enum Storage {
    #[default]
    Plain,
    Classic(Arc<Link>),
    S3(Arc<super::xts::Link>),
}

impl Storage {
    pub(crate) fn attach(chip: Chip, props: &Props) -> Result<Self> {
        match chip {
            Chip::Esp32 => Ok(Self::Classic(Link::attach(props)?)),
            Chip::Esp32S3 => Ok(Self::S3(super::xts::Link::attach(props)?)),
        }
    }

    pub(crate) fn active(&self) -> bool {
        match self {
            Self::Plain => false,
            Self::Classic(link) => link.active.load(Ordering::Acquire),
            Self::S3(link) => link.active(),
        }
    }

    pub(crate) fn program(&self, address: u32, data: &mut [u8]) -> bool {
        match self {
            Self::Plain => true,
            Self::Classic(link) => link.program(address, data),
            Self::S3(link) => link.program(address, data),
        }
    }

    pub(crate) fn read(
        &self,
        store: &RamStore,
        ram: bool,
        offset: u64,
        out: &mut [u8],
    ) -> MemResult {
        match self {
            Self::Classic(link) if !ram => link
                .reader
                .lock()
                .as_mut()
                .ok_or(BusError::BadAccess)?
                .read(store, offset, out),
            Self::S3(link) => link.read(store, ram, offset, out),
            _ => store.read_at(offset, out),
        }
    }

    pub(crate) fn write_ram(&self, store: &RamStore, offset: u64, data: &[u8]) -> MemResult {
        match self {
            Self::S3(link) => link.write_ram(store, offset, data),
            _ => store.write_at(offset, data),
        }
    }
}

use purecrypto::cipher::{Aes256, BlockCipher};

// The four FLASH_CRYPT_CONFIG fields cover 67, 65, 63 and 61 key bits,
// most significant first. Each contains three copies of the 19-bit
// physical line index, followed by its low bits to fill the field.
fn schedule(key: &[u8; 32], address: u32) -> Aes256 {
    let line = u128::from(address >> 5);
    let repeat = (line << 38) | (line << 19) | line;
    let field = |tail: u32| (repeat << tail) | (line & ((1 << tail) - 1));
    let high = (field(10) << 61) | (field(8) >> 4);
    let low = (field(8) << 124) | (field(6) << 61) | field(4);
    let mut k = *key;
    for (byte, tweak) in k
        .iter_mut()
        .zip(high.to_be_bytes().into_iter().chain(low.to_be_bytes()))
    {
        *byte ^= tweak;
    }
    Aes256::new(&k)
}

fn transform(key: &[u8; 32], address: u32, data: &mut [u8; 32], program: bool) {
    let aes = schedule(key, address);
    for block in data.as_chunks_mut::<16>().0 {
        // The flash engine uses the inverse AES direction for programming.
        block.reverse();
        if program {
            aes.decrypt_block(block);
        } else {
            aes.encrypt_block(block);
        }
        block.reverse();
    }
}

#[cfg(test)]
mod tests;
