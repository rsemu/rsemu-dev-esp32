use super::*;
use crate::{cache::Cache, efuse::Efuse, spi::Spi, system::System, testutil::snapshot_round_trip};
use rsemu_bus::spi::{ChipSelect, buses};
use rsemu_core::props::Value;
use rsemu_core::space::{MemAttrs, MemOps, RegionKind};
use rsemu_dev_storage::{flash::spinor::SpiNor, psram::Psram};

// Public XTS-AES-128 vector, Espressif Systems (Shanghai) CO LTD, 2024,
// CC0-1.0. ESP-IDF v5.5 8c750b088c7cd857d079c0eeb495da199b359461,
// components/hal/test_apps/crypto/main/xts_aes/{xts_aes_128_key.bin,
// xts_aes_params.h} (first case). Used only for the algorithm test.
#[test]
fn espressif_known_answer() {
    const FIXTURE: [u8; 32] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e,
        0x1f, 0x20,
    ];
    const CIPHERTEXT: [u8; 128] = [
        0x1a, 0x90, 0x01, 0x64, 0xfd, 0xc6, 0xee, 0x40, 0xce, 0x8c, 0x20, 0xc4, 0x73, 0x4b, 0x50,
        0xeb, 0xc8, 0x39, 0xab, 0x38, 0x25, 0x24, 0x88, 0xd7, 0x21, 0xc1, 0x8f, 0xe5, 0x0f, 0xd2,
        0x4f, 0xb2, 0xe9, 0xc2, 0x29, 0x1d, 0xbb, 0x8f, 0xcc, 0xf1, 0xbc, 0xb1, 0x49, 0xda, 0x69,
        0x7e, 0xa1, 0x64, 0xb3, 0x81, 0x80, 0x4c, 0xb3, 0x5f, 0x1a, 0x17, 0xb7, 0x63, 0x69, 0xb4,
        0xa0, 0x23, 0x3b, 0xf4, 0xa3, 0x68, 0x5e, 0x72, 0xcf, 0x2d, 0xa5, 0x92, 0x1b, 0xb0, 0x7a,
        0x9e, 0x0e, 0x28, 0x14, 0x45, 0xe9, 0x55, 0x5d, 0x3a, 0x1e, 0xf9, 0x12, 0x51, 0xfd, 0x59,
        0x56, 0x8b, 0x45, 0xb0, 0x42, 0x7a, 0xb1, 0x68, 0x2e, 0x73, 0x10, 0xe2, 0x9f, 0x43, 0xf6,
        0xfe, 0x2c, 0xbf, 0xd7, 0xd3, 0xce, 0x1e, 0x90, 0x32, 0x5d, 0xae, 0xd4, 0x6f, 0x82, 0x73,
        0x91, 0x8f, 0x58, 0xbe, 0x9d, 0xe4, 0xf6, 0x82,
    ];
    let cipher = Aes128Xts::new_from_key_bytes(&FIXTURE).unwrap();
    let plain = ::core::array::from_fn(|i| (i + 1) as u8);
    let mut data = plain;
    transform(&cipher, false, 0x16_0000, &mut data, true).unwrap();
    assert_eq!(data, CIPHERTEXT);
    transform(&cipher, false, 0x16_0000, &mut data, false).unwrap();
    assert_eq!(data, plain);
    // Check the position of every supported manual line against the
    // published full unit, including the upper half of the buffer.
    for size in 0..=2 {
        let len = 16usize << size;
        for offset in (0..UNIT).step_by(len) {
            let mut regs = Registers {
                size,
                address: 0x16_0000 + offset as u32,
                ..Default::default()
            };
            for (i, chunk) in plain[offset..offset + len]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
            {
                regs.plain[(offset % 64) / 4 + i] = u32::from_le_bytes(*chunk);
            }
            let line = regs.calculate(&cipher).unwrap();
            assert_eq!(&line.bytes[..len], &CIPHERTEXT[offset..offset + len]);
        }
    }
}

fn io(d: &dyn Device, name: &str) -> Arc<dyn MemOps> {
    let region = d.region(name).unwrap();
    let RegionKind::Io(ops) = region.kind() else {
        panic!("expected MMIO")
    };
    ops.clone()
}

fn wr(d: &dyn Device, off: u32, value: u32) {
    io(d, "regs")
        .write(u64::from(off), &value.to_le_bytes(), MemAttrs::DEFAULT)
        .unwrap();
}

struct Rig {
    system: System,
    xts: Xts,
    spi: Spi,
    cache: Cache,
    flash: Arc<RamStore>,
    ram: Arc<RamStore>,
    efuse: Efuse,
}

impl Rig {
    fn new(encrypted: bool) -> Self {
        let props = Props::new().with_hosts(Arc::default());
        let bus_props = props.clone().with("bus", "flash");
        let media = bus_props.clone().with("size", Value::Size(256 * 1024));
        let _flash = SpiNor::new(&media).unwrap();
        let _ram = Psram::new(&media.with("cs", 1u64)).unwrap();
        let bus = buses::open(props.hosts().unwrap(), "flash").unwrap();
        let array = |cs| bus.slave(ChipSelect(cs)).unwrap().memory().unwrap().store;
        let xts = Xts::new(&props).unwrap();
        let efuse = Efuse::new(
            &props
                .clone()
                .with("chip", "esp32s3")
                .with("seed", 0x10d3u64)
                .with("flash-encryption", encrypted),
        )
        .unwrap();
        let cache = Cache::new_esp32s3(&props).unwrap();
        let system = System::new(&props).unwrap();
        let spi = Spi::new(&bus_props.with("layout", "esp32s3-mem").with("xts", true)).unwrap();
        Self {
            xts,
            efuse,
            system,
            spi,
            cache,
            flash: array(0),
            ram: array(1),
        }
    }
    fn state(&self) -> u32 {
        let mut data = [0; 4];
        io(&self.xts, "regs")
            .read(STATE.into(), &mut data, MemAttrs::DEFAULT)
            .unwrap();
        u32::from_le_bytes(data)
    }
    fn stage(&self, address: u32, data: &[u8]) {
        wr(&self.xts, ADDRESS, address);
        wr(&self.xts, SIZE, (data.len() / 16).ilog2());
        for (i, word) in data.as_chunks::<4>().0.iter().enumerate() {
            wr(
                &self.xts,
                (address % 64) + 4 * i as u32,
                u32::from_le_bytes(*word),
            );
        }
        wr(&self.xts, TRIGGER, 1);
    }
    fn program(&self, address: u32, len: u32) {
        wr(&self.spi, 0, 1 << 30);
        wr(&self.spi, 4, (len << 24) | address);
        wr(&self.spi, 0, 1 << 25);
    }
    fn write(&self, address: u32, data: &[u8]) {
        self.stage(address, data);
        assert_eq!(self.state(), 2);
        wr(&self.xts, RELEASE, 1);
        assert_eq!(self.state(), 3);
        self.program(address, data.len() as u32);
        wr(&self.xts, DESTROY, 1);
        assert_eq!(self.state(), 0);
    }
}
#[test]
fn spi1_programs_ciphertext_and_both_cache_windows_use_the_physical_address() {
    let r = Rig::new(true);
    wr(&r.system, 0x4c, 1);
    let data = ::core::array::from_fn::<_, 64, _>(|i| i as u8);
    r.write(0xffc0, &data);
    r.write(0x10000, &data);
    let mut raw = [0; 128];
    r.flash.read_at(0xffc0, &mut raw).unwrap();
    assert_ne!(&raw[..64], &data);
    assert_ne!(&raw[..64], &raw[64..]);
    r.cache.set_entry(7, 0);
    r.cache.set_entry(8, 1);
    for name in ["ibus", "dbus"] {
        let window = io(&r.cache, name);
        let mut out = [0; 128];
        window.read(0x7ffc0, &mut out, MemAttrs::DEFAULT).unwrap();
        assert_eq!(&out[..64], &data);
        assert_eq!(&out[64..], &data);
        assert!(window.write(0x7ffc0, &[2], MemAttrs::DEFAULT).is_err());
    }
}
#[test]
fn manual_encryption_needs_a_key_enable_and_matching_released_line() {
    let plain = Rig::new(false);
    wr(&plain.system, 0x4c, 1);
    plain.stage(0, &[5; 16]);
    assert_eq!(plain.state(), 0);
    plain.program(0, 16);
    let r = Rig::new(true);
    r.stage(0, &[5; 16]);
    assert_eq!(r.state(), 0);
    wr(&r.system, 0x4c, 1);
    wr(&r.xts, ADDRESS, 1);
    wr(&r.xts, TRIGGER, 1);
    assert_eq!(r.state(), 0);
    r.stage(0, &[5; 16]);
    r.program(0, 16);
    wr(&r.xts, RELEASE, 1);
    r.program(16, 16);
    r.program(0, 32);
    wr(&r.xts, DESTROY, 1);
    r.program(0, 16);
    for rig in [r, plain] {
        let mut raw = [0; 32];
        rig.flash.read_at(0, &mut raw).unwrap();
        assert_eq!(raw, [0xff; 32]);
    }
}
#[test]
fn snapshot_restores_the_pending_program_and_reset_keeps_storage() {
    let r = Rig::new(true);
    wr(&r.system, 0x4c, 1);
    r.stage(0x30, &[0xc3; 16]);
    wr(&r.xts, RELEASE, 1);
    let s = Rig::new(true);
    for (a, b) in [
        (&r.efuse as &dyn Device, &s.efuse as &dyn Device),
        (&r.system, &s.system),
        (&r.xts, &s.xts),
    ] {
        snapshot_round_trip(a, b, a.class().name, a.class().version);
    }
    assert_eq!(s.state(), 3);
    s.program(0x30, 16);
    s.xts.reset(ResetKind::Cold);
    s.system.reset(ResetKind::Cold);
    s.efuse.reset(ResetKind::Cold);
    assert_eq!(s.state(), 0);
    s.cache.set_entry(0, 0);
    let mut out = [0; 16];
    io(&s.cache, "dbus")
        .read(0x30, &mut out, MemAttrs::DEFAULT)
        .unwrap();
    assert_eq!(out, [0xc3; 16]);
}
#[test]
fn psram_partial_writes_preserve_neighbors_and_use_a_separate_address_domain() {
    let r = Rig::new(true);
    wr(&r.system, 0x4c, 1);
    r.write(0x60, &[0x6b; 32]);
    r.cache.set_entry(0, 1 << 15);
    let dbus = io(&r.cache, "dbus");
    let mut data = [0x6b; 256];
    dbus.write(0, &data, MemAttrs::DEFAULT).unwrap();
    let mut raw = [0; 32];
    let mut flash = [0; 32];
    r.ram.read_at(0x60, &mut raw).unwrap();
    r.flash.read_at(0x60, &mut flash).unwrap();
    assert_ne!(raw, flash);
    assert_ne!(raw, [0x6b; 32]);
    dbus.write(126, &[1, 2, 3, 4], MemAttrs::DEFAULT).unwrap();
    data[126..130].copy_from_slice(&[1, 2, 3, 4]);
    let mut out = [0; 256];
    dbus.read(0, &mut out, MemAttrs::DEFAULT).unwrap();
    assert_eq!(out, data);
}

#[test]
fn spi_user_program_takes_the_released_line_and_raw_reads_return_ciphertext() {
    let r = Rig::new(true);
    wr(&r.system, 0x4c, 1);
    r.stage(0x90, &[0xdb; 16]);
    wr(&r.xts, RELEASE, 1);
    wr(&r.spi, 0, 1 << 30);
    wr(&r.spi, 0x18, (1 << 31) | (1 << 30) | (1 << 27));
    wr(&r.spi, 0x1c, 23 << 26);
    wr(&r.spi, 0x20, (7 << 28) | 2);
    wr(&r.spi, 0x24, 127);
    wr(&r.spi, 4, 0x90);
    wr(&r.spi, 0, 1 << 18);
    wr(&r.xts, DESTROY, 1);
    wr(&r.system, 0x4c, 0);
    wr(&r.spi, 0x18, (1 << 31) | (1 << 30) | (1 << 28));
    wr(&r.spi, 0x20, (7 << 28) | 3);
    wr(&r.spi, 0x28, 127);
    wr(&r.spi, 0, 1 << 18);
    let mut raw = [0; 16];
    r.flash.read_at(0x90, &mut raw).unwrap();
    assert_ne!(raw, [0xdb; 16]);
    for (i, word) in raw.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(r.spi.peek(0x58 + 4 * i as u32), u32::from_le_bytes(*word));
    }
    r.cache.set_entry(0, 0);
    let mut out = [0; 16];
    io(&r.cache, "dbus")
        .read(0x90, &mut out, MemAttrs::DEFAULT)
        .unwrap();
    assert_eq!(out, [0xdb; 16]);
}
