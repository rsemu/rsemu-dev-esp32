//! The ROMs' SPI flash driver: `esp_rom_spiflash_*` and the older
//! `SPIRead`/`SPIWrite`/`SPIEraseSector` names (`esp_rom_spiflash.h`,
//! `rom/spi_flash.h`).
//!
//! Raw reads come straight off the flash array. Programs and
//! erases go to the part as SPI NOR frames on the flash bus — `WREN`
//! (0x06), `PP` (0x02) a page at a time, `SE` (0x20), `BE` (0xd8), `CE`
//! (0xc7) — so the part's own rules (and its record that the array changed)
//! hold. The part completes them at once, so "wait idle" has nothing to
//! wait for.
//!
//! The ROM's flash parameters, `esp_rom_spiflash_chip_t` (`device_id`,
//! `chip_size`, `block_size`, `sector_size`, `page_size`, `status_mask`), live
//! where the ROM keeps them: `g_rom_flashchip` at `0x3ffae270` on the ESP32,
//! and on the S3 behind the pointer `rom_spiflash_legacy_data` at
//! `0x3fceffe4` — at `0x3fceff00` here, in the ROM's own data RAM.
//!
//! Encrypted writes use the mapped storage controller and SPI1. See
//! Espressif ESP-IDF v5.5 esp_rom_spiflash.h and spi_flash_encrypted_ll.h.
//! The ROM helpers report failure for unsupported or unfinished writes.

use alloc::vec::Vec;

use super::libc::bytes;
use super::{Func, Rom};
use crate::Chip;
use rsemu_bus::spi::ChipSelect;
use rsemu_core::space::{AddressSpace, MemAttrs};
use rsemu_core::value::Width;
use rsemu_cpu_xtensa::native::{NativeCall, Outcome};

pub(super) fn functions(chip: Chip, t: &mut Vec<(&'static str, Func)>) {
    let prepare: Func = match chip {
        Chip::Esp32 => prepare_classic,
        Chip::Esp32S3 => ok,
    };
    t.extend_from_slice(&[
        ("esp_rom_spiflash_read", read as Func),
        ("esp_rom_spiflash_write", write),
        ("esp_rom_spiflash_write_encrypted", write_encrypted),
        ("esp_rom_spiflash_erase_sector", erase_sector),
        ("esp_rom_spiflash_erase_block", erase_block),
        ("esp_rom_spiflash_erase_chip", erase_chip),
        ("esp_rom_spiflash_erase_area", erase_area),
        ("SPIEraseArea", erase_area),
        ("esp_rom_spiflash_config_param", config_param),
        ("esp_rom_spiflash_wait_idle", ok),
        ("esp_rom_spiflash_unlock", ok),
        ("esp_rom_spiflash_lock", ok),
        ("SPILock", ok),
        ("esp_rom_spiflash_attach", ok),
        // SelectSpiQIO routes WP and HD to pads. The flash bus already
        // has its lines connected, independently of the GPIO matrix.
        ("esp_rom_spiflash_select_qio_pins", ok),
        ("esp_rom_spiflash_config_clk", ok),
        ("esp_rom_spiflash_config_readmode", ok),
        ("SPIMasterReadModeCnfig", ok),
        ("esp_rom_spiflash_enable_write", enable_write),
        ("SPI_write_enable", enable_write),
        ("esp_rom_spiflash_write_disable", write_disable),
        ("esp_rom_spiflash_read_status", read_status),
        ("esp_rom_spiflash_read_statushigh", read_statushigh),
        ("esp_rom_spiflash_write_status", write_status),
        ("esp_rom_spiflash_read_user_cmd", read_user_cmd),
        ("esp_rom_spiflash_write_encrypted_enable", encrypted_enable),
        (
            "esp_rom_spiflash_write_encrypted_disable",
            encrypted_disable,
        ),
        ("esp_rom_spiflash_prepare_encrypted_data", prepare),
        ("esp_rom_spi_set_op_mode", ok),
        ("esp_rom_spi_set_dtr_swap_mode", ok),
        ("esp_rom_spi_set_address_bit_len", ok),
        ("esp_rom_opiflash_write", write),
        ("esp_rom_opiflash_erase_sector", erase_sector),
        ("esp_rom_opiflash_erase_block_64k", erase_block),
        ("esp_rom_opiflash_erase_area", erase_area),
    ]);
}

/// The S3's chip struct, in the ROM's data RAM, and the pointer to it.
const S3_CHIP: u32 = 0x3fce_ff00;
const S3_CHIP_PTR: u32 = 0x3fce_ffe4;
/// The ESP32's `g_rom_flashchip`.
const ESP32_CHIP: u32 = 0x3ffa_e270;

fn chip_struct(chip: Chip) -> u32 {
    match chip {
        Chip::Esp32 => ESP32_CHIP,
        Chip::Esp32S3 => S3_CHIP,
    }
}

/// One frame to the flash: `tx` out, then `rx` bytes in.
pub(super) fn frame(rom: &Rom, tx: &[u8], rx: usize) -> Vec<u8> {
    let bus = rom.bus();
    let prev = bus.selected();
    bus.select(Some(ChipSelect(0)));
    for &b in tx {
        bus.transfer(u32::from(b));
    }
    let out = (0..rx).map(|_| bus.transfer(0) as u8).collect();
    bus.select(None);
    if prev.is_some() {
        bus.select(prev);
    }
    out
}

fn flash_len(rom: &Rom) -> u64 {
    rom.bus()
        .slave(ChipSelect(0))
        .and_then(|s| s.memory())
        .map_or(0, |m| m.store.len())
}

/// What the ROM's boot leaves in its flash parameters: the part's JEDEC id
/// and size, 64 KiB blocks, 4 KiB sectors, 256-byte pages.
pub(super) fn boot_init(rom: &Rom, space: &AddressSpace, attrs: MemAttrs) {
    let id = frame(rom, &[0x9f], 3);
    let device_id = (u32::from(id[0]) << 16) | (u32::from(id[1]) << 8) | u32::from(id[2]);
    let size = flash_len(rom) as u32;
    let at = chip_struct(rom.chip());
    for (i, v) in [device_id, size, 0x1_0000, 0x1000, 0x100, 0xffff]
        .into_iter()
        .enumerate()
    {
        let _ = space.write(
            u64::from(at) + 4 * i as u64,
            Width::U32,
            u64::from(v),
            attrs,
        );
    }
    // dummy_len_plus[3] and sig_matrix.
    let _ = space.write(u64::from(at) + 24, Width::U32, 0, attrs);
    if rom.chip() == Chip::Esp32S3 {
        let _ = space.write(
            u64::from(S3_CHIP_PTR),
            Width::U32,
            u64::from(S3_CHIP),
            attrs,
        );
    }
}

fn ok(_: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_read(src, dst, len)`.
fn read(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    read_into(rom, c)
}

/// The read itself, for the other names that share it.
pub(super) fn read_into(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (src, dst, len) = (c.arg(0), c.arg(1), c.arg(2));
    let Some(mem) = rom.bus().slave(ChipSelect(0)).and_then(|s| s.memory()) else {
        c.ret(1);
        return Outcome::Done;
    };
    let size = mem.store.len();
    let mut done = 0u32;
    let mut buf = alloc::vec![0u8; 4096.min(len as usize)];
    while done < len {
        let k = 4096.min(len - done) as usize;
        let at = u64::from(src.wrapping_add(done)) % size.max(1);
        let b = &mut buf[..k];
        if at + k as u64 <= size {
            let _ = mem.store.read_at(at, b);
        } else {
            for (i, x) in b.iter_mut().enumerate() {
                let mut one = [0u8];
                let _ = mem.store.read_at((at + i as u64) % size, &mut one);
                *x = one[0];
            }
        }
        c.write_bytes(dst.wrapping_add(done), b);
        done += k as u32;
    }
    c.ret(0);
    Outcome::Done
}

fn addr3(a: u32) -> [u8; 3] {
    [(a >> 16) as u8, (a >> 8) as u8, a as u8]
}

/// `esp_rom_spiflash_write(dst, src, len)`: page programs.
fn write(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (dst, src, len) = (c.arg(0), c.arg(1), c.arg(2));
    let data = bytes(c, src, len.min(16 << 20));
    let mut at = dst;
    let mut rest: &[u8] = &data;
    while !rest.is_empty() {
        let room = (0x100 - (at & 0xff)) as usize;
        let k = room.min(rest.len());
        let mut tx = alloc::vec![0x02];
        tx.extend_from_slice(&addr3(at));
        tx.extend_from_slice(&rest[..k]);
        if rom.chip() == Chip::Esp32 && !rom.storage.program(at, &mut tx[4..]) {
            c.ret(1);
            return Outcome::Done;
        }
        frame(rom, &[0x06], 0);
        frame(rom, &tx, 0);
        at = at.wrapping_add(k as u32);
        rest = &rest[k..];
    }
    c.charge(u64::from(len) / 4);
    c.ret(0);
    Outcome::Done
}

// The ESP32-S3's SYSTEM and memory SPI1 register addresses. These ROM
// services access the mapped devices just as a guest driver would.
const MANUAL_CTRL: u32 = 0x600c_004c;
const XTS: u32 = 0x600c_c000;
const SPI1: u32 = 0x6000_2000;

const CLASSIC_FLASH: u32 = 0x3ff5_b000;
const CLASSIC_SPI1: u32 = 0x3ff4_2000;

fn manual(rom: &Rom) -> (u32, u32) {
    match rom.chip() {
        Chip::Esp32 => (0x3ff0_00c8, crate::flashcrypt::ENABLE | 1),
        Chip::Esp32S3 => (MANUAL_CTRL, 1),
    }
}

fn encrypted_enable(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (ctrl, mask) = manual(rom);
    if let Some(value) = c.read(ctrl, 4) {
        c.write(ctrl, 4, value | mask);
    }
    Outcome::Done
}

fn encrypted_disable(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (ctrl, mask) = manual(rom);
    if let Some(value) = c.read(ctrl, 4) {
        c.write(ctrl, 4, value & !mask);
    }
    Outcome::Done
}

fn stage_classic(c: &mut NativeCall<'_, '_>, addr: u32, data: &[u8; 32]) -> bool {
    c.write_bytes(CLASSIC_FLASH, data)
        && c.write(CLASSIC_FLASH + 0x24, 4, addr)
        && c.write(CLASSIC_FLASH + 0x20, 4, 1)
        && c.read(CLASSIC_FLASH + 0x28, 4) == Some(1)
}

fn prepare_classic(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (addr, src) = (c.arg(0), c.arg(1));
    let mut data = [0; 32];
    let ready = rom.storage.active()
        && src & 3 == 0
        && src.checked_add(32).is_some()
        && c.read_bytes(src, &mut data)
        && stage_classic(c, addr, &data);
    c.ret(u32::from(!ready));
    Outcome::Done
}

fn write_encrypted(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (dst, src, len) = (c.arg(0), c.arg(1), c.arg(2));
    let result = encrypted_program(rom, c, dst, src, len);
    c.ret(u32::from(!result));
    Outcome::Done
}

fn encrypted_program(rom: &Rom, c: &mut NativeCall<'_, '_>, dst: u32, src: u32, len: u32) -> bool {
    let Some(memory) = rom.bus().slave(ChipSelect(0)).and_then(|s| s.memory()) else {
        return false;
    };
    let classic = rom.chip() == Chip::Esp32;
    let spi = if classic { CLASSIC_SPI1 } else { SPI1 };
    let (ctrl, enable) = manual(rom);
    if !rom.storage.active()
        || (dst | len) & 31 != 0
        || src & 3 != 0
        || src.checked_add(len).is_none()
        || u64::from(dst) + u64::from(len) > memory.store.len().min(1 << 24)
        || (!classic && c.read(XTS + 0x58, 4) != Some(0))
    {
        return false;
    }
    let Some(previous) = c.read(ctrl, 4) else {
        return false;
    };
    if !c.write(ctrl, 4, previous | enable) {
        return false;
    }
    let mut success = classic || (c.write(XTS + 0x40, 4, 1) && c.write(XTS + 0x44, 4, 0));
    for off in (0..len).step_by(32) {
        let addr = dst + off;
        let mut block = [0; 32];
        let mut check = [0; 32];
        success = success
            && c.read_bytes(src + off, &mut block)
            && (if classic {
                stage_classic(c, addr, &block)
            } else {
                c.write_bytes(XTS + (addr % 64), &block)
                    && c.write(XTS + 0x48, 4, addr)
                    && c.write(XTS + 0x4c, 4, 1)
                    && c.read(XTS + 0x58, 4) == Some(2)
                    && c.write(XTS + 0x50, 4, 1)
                    && c.read(XTS + 0x58, 4) == Some(3)
            })
            && c.write(spi, 4, 1 << 30)
            && c.write(spi + 4, 4, (32 << 24) | addr)
            && c.write(spi, 4, 1 << 25)
            && rom
                .storage
                .read(&memory.store, false, u64::from(addr), &mut check)
                .is_ok()
            && check == block;
        if (!classic && !c.write(XTS + 0x54, 4, 1)) || !success {
            success = false;
            break;
        }
    }
    c.write(ctrl, 4, previous) && success
}

fn erase(rom: &Rom, cmd: u8, addr: Option<u32>) {
    frame(rom, &[0x06], 0);
    let mut tx = alloc::vec![cmd];
    if let Some(a) = addr {
        tx.extend_from_slice(&addr3(a));
    }
    frame(rom, &tx, 0);
}

fn erase_sector(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let n = c.arg(0);
    erase(rom, 0x20, Some(n.wrapping_mul(0x1000)));
    c.ret(0);
    Outcome::Done
}

fn erase_block(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let n = c.arg(0);
    erase(rom, 0xd8, Some(n.wrapping_mul(0x1_0000)));
    c.ret(0);
    Outcome::Done
}

fn erase_chip(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    erase(rom, 0xc7, None);
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_erase_area(start, len)`: whole sectors, `start` and
/// `len` multiples of 4 KiB (else `ESP_ROM_SPIFLASH_RESULT_ERR`).
fn erase_area(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (start, len) = (c.arg(0), c.arg(1));
    if start % 0x1000 != 0 || len % 0x1000 != 0 {
        c.ret(1);
        return Outcome::Done;
    }
    let mut at = start;
    while at < start.wrapping_add(len) {
        if at % 0x1_0000 == 0 && start.wrapping_add(len) - at >= 0x1_0000 {
            erase(rom, 0xd8, Some(at));
            at += 0x1_0000;
        } else {
            erase(rom, 0x20, Some(at));
            at += 0x1000;
        }
    }
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_config_param(id, size, block, sector, page, mask)`.
fn config_param(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let at = chip_struct(rom.chip());
    for i in 0..6 {
        let v = c.arg(i);
        c.write(at + 4 * i, 4, v);
    }
    c.ret(0);
    Outcome::Done
}

fn enable_write(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    frame(rom, &[0x06], 0);
    c.ret(0);
    Outcome::Done
}

fn write_disable(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    frame(rom, &[0x04], 0);
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_read_status(chip, &status)`: `RDSR` (0x05).
fn read_status(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let p = c.arg(1);
    let v = frame(rom, &[0x05], 1)[0];
    c.write(p, 4, u32::from(v));
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_read_statushigh(chip, &status)`: `RDSR2` (0x35),
/// shifted into the high byte as the ROM reports it.
fn read_statushigh(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let p = c.arg(1);
    let v = frame(rom, &[0x35], 1)[0];
    c.write(p, 4, u32::from(v) << 8);
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_write_status(chip, value)`: `WRSR` (0x01) with both
/// status bytes.
fn write_status(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let v = c.arg(1);
    frame(rom, &[0x06], 0);
    frame(rom, &[0x01, v as u8, (v >> 8) as u8], 0);
    c.ret(0);
    Outcome::Done
}

/// `esp_rom_spiflash_read_user_cmd(&status, cmd)`: one byte back from an
/// arbitrary read command.
fn read_user_cmd(rom: &Rom, c: &mut NativeCall<'_, '_>) -> Outcome {
    let (p, cmd) = (c.arg(0), c.arg(1));
    let v = frame(rom, &[cmd as u8], 1)[0];
    c.write(p, 4, u32::from(v));
    c.ret(0);
    Outcome::Done
}
