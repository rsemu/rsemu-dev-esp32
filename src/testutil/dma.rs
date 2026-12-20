//! A peripheral on a real GDMA channel pair with descriptors in internal RAM.

use super::*;
use crate::dmadesc::{OWNER, SUC_EOF};
use crate::gdma::{Gdma, GdmaLink, OUT_EOF};
use rsemu_core::space::{AddressSpace, RamStore, Region};

const BASE: u32 = 0x3fc8_8000;
const TX: u32 = 0x100;
const RX: u32 = 0x2000;

pub(crate) struct Board {
    pub(crate) dma: Gdma,
    ram: Arc<RamStore>,
    _space: Arc<AddressSpace>,
}

impl Board {
    pub(crate) fn new(peripheral: u32) -> Board {
        let ram = Arc::new(RamStore::new(0x4000));
        let space = Arc::new(AddressSpace::new("mem", 32));
        space
            .topology()
            .map(Region::ram("ram", Arc::clone(&ram)), u64::from(BASE))
            .unwrap();
        let dma = Gdma::with_link(Arc::new(GdmaLink::new()));
        dma.attach_space(&space);
        dma.plug();
        dma.poke(0xa8, peripheral);
        dma.poke(0x48, peripheral);
        Board {
            dma,
            ram,
            _space: space,
        }
    }

    fn descriptor(&self, at: u32, flags: u32, buf: u32, next: u32) {
        for (i, word) in [flags, BASE + buf, next].iter().enumerate() {
            self.ram
                .write_at(u64::from(at) + 4 * i as u64, &word.to_le_bytes())
                .unwrap();
        }
    }

    /// Each fragment ends with EOF, even if a block straddles two.
    pub(crate) fn tx(&self, parts: &[&[u8]]) {
        let mut buf = TX;
        for (i, part) in parts.iter().enumerate() {
            let len = part.len() as u32;
            let at = 16 * i as u32;
            let next = if i + 1 == parts.len() {
                0
            } else {
                BASE + at + 16
            };
            self.ram.write_at(u64::from(buf), part).unwrap();
            self.descriptor(at, OWNER | SUC_EOF | len << 12 | len, buf, next);
            buf += len.next_multiple_of(4);
        }
        self.dma.poke(0x80, (1 << 21) | (BASE & 0xfffff));
    }

    pub(crate) fn rx(&self, len: u32) {
        self.descriptor(0x80, OWNER | len, RX, 0);
        self.dma.poke(0x20, (1 << 22) | ((BASE + 0x80) & 0xfffff));
    }

    pub(crate) fn output(&self, len: u32) -> Vec<u8> {
        let mut header = [0; 4];
        self.ram.read_at(0x80, &mut header).unwrap();
        assert_eq!(u32::from_le_bytes(header), SUC_EOF | len << 12 | len);
        let mut out = alloc::vec![0; len as usize];
        self.ram.read_at(u64::from(RX), &mut out).unwrap();
        out
    }

    /// Sample the peripheral from a synchronous GDMA interrupt.
    pub(crate) fn on_eof(&self, check: impl Fn() + Send + Sync + 'static) -> Arc<Probe> {
        struct Observer<F>(F);
        impl<F: Fn() + Send + Sync> WireSink for Observer<F> {
            fn set_level(&self, _src: WireId, _line: u32, level: Level) {
                if level.is_high() {
                    (self.0)();
                }
            }
        }
        let id = WireIdAllocator::new().alloc();
        let observed = Probe::new();
        let wire = Wire::builder()
            .source(id)
            .sink(Arc::new(Observer(check)), 0)
            .sink(Arc::clone(&observed) as Arc<dyn WireSink>, 0)
            .build_shared();
        self.dma
            .connect("out-irq0", WireSource::new(wire, id))
            .unwrap();
        self.dma.poke(0x70, OUT_EOF);
        observed
    }
}
