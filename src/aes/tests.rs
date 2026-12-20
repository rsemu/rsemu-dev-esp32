use super::*;
use crate::testutil::snapshot_round_trip;
use alloc::vec::Vec;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// FIPS 197 Appendix C: the plaintext, and (key, ciphertext) per size.
const PLAIN: &str = "00112233445566778899aabbccddeeff";
const C1: (&str, &str) = (
    "000102030405060708090a0b0c0d0e0f",
    "69c4e0d86a7b0430d8cdb78070b4c55a",
);
const C2: (&str, &str) = (
    "000102030405060708090a0b0c0d0e0f1011121314151617",
    "dda97ca4864cdfe06eaf70a0ec0d7191",
);
const C3: (&str, &str) = (
    "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
    "8ea2b7ca516745bfeafc49904b496089",
);

fn le_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn esp32_run(aes: &Aes, mode: u32, key: &[u32], text: &[u32]) -> [u32; 4] {
    aes.regs.write(ESP32_MODE, mode, !0);
    for (i, k) in key.iter().enumerate() {
        aes.regs.write(ESP32_KEY + 4 * i as u32, *k, !0);
    }
    for (i, t) in text.iter().enumerate() {
        aes.regs.write(ESP32_TEXT + 4 * i as u32, *t, !0);
    }
    aes.regs.write(ESP32_START, 1, !0);
    assert_eq!(aes.peek(ESP32_IDLE), 1);
    ::core::array::from_fn(|i| aes.peek(ESP32_TEXT + 4 * i as u32))
}

#[test]
fn esp32_matches_fips_197_in_memory_order() {
    let aes = Aes::for_chip(Chip::Esp32);
    assert_eq!(aes.peek(ESP32_ENDIAN), 0x3f);
    for (size, (key, ct)) in [C1, C2, C3].into_iter().enumerate() {
        let size = size as u32;
        let k = le_words(&hex(key));
        let out = esp32_run(&aes, size, &k, &le_words(&hex(PLAIN)));
        assert_eq!(out.to_vec(), le_words(&hex(ct)), "encrypt, mode {size}");
        let back = esp32_run(&aes, size | 4, &k, &out);
        assert_eq!(back.to_vec(), le_words(&hex(PLAIN)), "decrypt, mode {size}");
    }
}

#[test]
fn esp32_endianness_zero_reverses_words_and_bytes() {
    let aes = Aes::for_chip(Chip::Esp32);
    aes.regs.write(ESP32_ENDIAN, 0, !0);
    // With every endianness bit clear, register n-1-i holds word i,
    // most significant byte first (Tables 14.3-2 and 14.3-5).
    let be_rev = |bytes: &[u8]| -> Vec<u32> {
        let mut w: Vec<u32> = bytes
            .chunks(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        w.reverse();
        w
    };
    let out = esp32_run(&aes, 2, &be_rev(&hex(C3.0)), &be_rev(&hex(PLAIN)));
    assert_eq!(out.to_vec(), be_rev(&hex(C3.1)));
    // Mixed: input text in memory order (bits 3:2 set), output reversed.
    aes.regs.write(ESP32_ENDIAN, 0x0f, !0);
    let out = esp32_run(&aes, 0, &le_words(&hex(C1.0)), &le_words(&hex(PLAIN)));
    assert_eq!(out.to_vec(), be_rev(&hex(C1.1)));
}

#[test]
fn esp32_reserved_modes_change_nothing() {
    let aes = Aes::for_chip(Chip::Esp32);
    let out = esp32_run(&aes, 3, &[1; 8], &[5, 6, 7, 8]);
    assert_eq!(out, [5, 6, 7, 8]);
}

#[test]
fn s3_typical_mode_matches_fips_197() {
    let aes = Aes::for_chip(Chip::Esp32S3);
    for (mode, (key, ct)) in [(0, C1), (2, C3)] {
        for (i, k) in le_words(&hex(key)).iter().enumerate() {
            aes.regs.write(S3_KEY + 4 * i as u32, *k, !0);
        }
        for (i, t) in le_words(&hex(PLAIN)).iter().enumerate() {
            aes.regs.write(S3_TEXT_IN + 4 * i as u32, *t, !0);
        }
        aes.regs.write(S3_MODE, mode, !0);
        aes.regs.write(S3_TRIGGER, 1, !0);
        assert_eq!(aes.peek(S3_STATE), 0);
        let out: Vec<u32> = (0..4).map(|i| aes.peek(S3_TEXT_OUT + 4 * i)).collect();
        assert_eq!(out, le_words(&hex(ct)));
        // Decrypt: feed the result back in.
        for (i, t) in out.iter().enumerate() {
            aes.regs.write(S3_TEXT_IN + 4 * i as u32, *t, !0);
        }
        aes.regs.write(S3_MODE, mode | 4, !0);
        aes.regs.write(S3_TRIGGER, 1, !0);
        let back: Vec<u32> = (0..4).map(|i| aes.peek(S3_TEXT_OUT + 4 * i)).collect();
        assert_eq!(back, le_words(&hex(PLAIN)));
    }
}

#[test]
fn s3_dma_without_blocks_and_reserved_sizes_start_nothing() {
    let aes = Aes::for_chip(Chip::Esp32S3);
    aes.regs.write(S3_TEXT_IN, 0x1234, !0);
    aes.regs.write(S3_MODE, 1, !0);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert_eq!(aes.peek(S3_TEXT_OUT), 0, "AES-192 is reserved on the S3");
    aes.regs.write(S3_MODE, 0, !0);
    aes.regs.write(S3_DMA_ENABLE, 1, !0);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert_eq!(aes.peek(S3_TEXT_OUT), 0, "DMA never replaces TEXT_OUT");
    aes.regs.write(S3_TEXT_OUT, 9, !0);
    assert_eq!(aes.peek(S3_TEXT_OUT), 0, "TEXT_OUT is read-only");
    aes.regs.write(0x50, 0xfeed, !0);
    assert_eq!(aes.peek(0x50), 0xfeed, "IV_MEM is stored");
}

#[test]
fn a_snapshot_round_trips() {
    for chip in [Chip::Esp32, Chip::Esp32S3] {
        let aes = Aes::for_chip(chip);
        for i in 0..16 {
            aes.regs.write(4 * i, i * 0x0101_0101, !0);
        }
        aes.regs.write(0x48, 1, !0);
        aes.regs.write(0, 1, !0);
        let restored = Aes::for_chip(chip);
        snapshot_round_trip(&aes, &restored, CLASS_NAME, STATE_VERSION);
        let want = aes.regs.state.lock().clone();
        assert_eq!(*restored.regs.state.lock(), want);
    }
}

use crate::testutil::{Probe, dma::Board, probe_wire};

fn load_words(aes: &Aes, base: u32, bytes: &[u8]) {
    for (i, word) in le_words(bytes).iter().enumerate() {
        aes.regs.write(base + 4 * i as u32, *word, !0);
    }
}

fn iv(aes: &Aes) -> Vec<u8> {
    (0..4)
        .flat_map(|i| aes.peek(S3_IV_MEM + 4 * i).to_le_bytes())
        .collect()
}

fn dma_aes(b: &Board) -> Aes {
    let aes = Aes::build(Chip::Esp32S3, Arc::clone(b.dma.link()));
    aes.regs.write(S3_DMA_ENABLE, 1, !0);
    aes
}

#[test]
fn s3_dma_encrypt_and_decrypt_sp800_38a() {
    // NIST SP 800-38A Appendix F. First two AES-128 blocks, or the
    // first 16 segments for CFB8. The tuple gives mode, output, next IV.
    let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
    let initial = "000102030405060708090a0b0c0d0e0f";
    for (mode, output, next) in [
        (
            0,
            "3ad77bb40d7a3660a89ecaf32466ef97f5d3d58503b9699de785895a96fdbaaf",
            initial,
        ),
        (
            1,
            "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2",
            "5086cb9b507219ee95db113a917678b2",
        ),
        (
            2,
            "3b3fd92eb72dad20333449f8e83cfb4a7789508d16918f03f53c52dac54ed825",
            "d9a4dada0892239f6b8b3d7680e15674",
        ),
        (
            3,
            "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff",
            "f0f1f2f3f4f5f6f7f8f9fafbfcfdff01",
        ),
        (
            4,
            "3b79424c9c0dd436bace9e0ed4586a4f",
            "3b79424c9c0dd436bace9e0ed4586a4f",
        ),
        (
            5,
            "3b3fd92eb72dad20333449f8e83cfb4ac8a64537a0b3a93fcde3cdad9f1ce58b",
            "c8a64537a0b3a93fcde3cdad9f1ce58b",
        ),
    ] {
        let b = Board::new(6);
        let aes = dma_aes(&b);
        load_words(&aes, S3_KEY, &hex("2b7e151628aed2a6abf7158809cf4f3c"));
        let ciphertext = hex(output);
        let p = &plain[..ciphertext.len()];
        let c = &ciphertext[..];
        let len = c.len() as u32;
        for (direction, src, dest) in [(0, p, c), (4, c, p)] {
            let start = if mode == 3 {
                "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff"
            } else {
                initial
            };
            load_words(&aes, S3_IV_MEM, &hex(start));
            b.tx(&[&src[..7], &src[7..]]);
            b.rx(len);
            aes.regs.write(S3_MODE, direction, !0);
            aes.regs.write(S3_BLOCK_MODE, mode, !0);
            aes.regs.write(S3_BLOCK_NUM, len / 16, !0);
            aes.regs.write(S3_TRIGGER, 1, !0);
            assert_eq!(aes.peek(S3_STATE), 2);
            assert_eq!(
                b.output(len),
                dest,
                "block mode {mode}, AES_MODE {direction}"
            );
            assert_eq!(iv(&aes), hex(next), "next IV for mode {mode}");
            aes.regs.write(S3_DMA_EXIT, 1, !0);
            assert_eq!(aes.peek(S3_STATE), 0);
        }
    }
}

#[test]
fn s3_dma_ctr_increment_width() {
    for (inc, next) in [
        (0, "0000000000000000000000ff00000000"),
        (1, "00000000000000000000010000000000"),
    ] {
        let b = Board::new(6);
        let aes = dma_aes(&b);
        load_words(&aes, S3_IV_MEM, &hex("0000000000000000000000ffffffffff"));
        b.tx(&[&[0; 16]]);
        b.rx(16);
        aes.regs.write(S3_BLOCK_MODE, 3, !0);
        aes.regs.write(S3_INC_SEL, inc, !0);
        aes.regs.write(S3_BLOCK_NUM, 1, !0);
        aes.regs.write(S3_TRIGGER, 1, !0);
        assert_eq!(iv(&aes), hex(next));
    }
}

#[test]
fn s3_dma_busy_done_and_pending_interrupt_are_distinct() {
    let b = Board::new(6);
    let aes = dma_aes(&b);
    let irq = Probe::new();
    aes.connect("irq", probe_wire(&irq)).unwrap();
    let regs = Arc::clone(&aes.regs);
    let observed = Arc::clone(&irq);
    let eof = b.on_eof(move || {
        assert_eq!(regs.read(S3_STATE, false), 1, "working during GDMA");
        assert!(!observed.high());
    });
    // Interrupt-driven transfer with repeated FIPS 197 C.3 blocks.
    b.tx(&[&hex(PLAIN).repeat(128)]);
    b.rx(2048);
    load_words(&aes, S3_KEY, &hex(C3.0));
    aes.regs.write(S3_MODE, 2, !0);
    aes.regs.write(S3_INT_ENA, 1, !0);
    aes.regs.write(S3_BLOCK_NUM, 128, !0);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert_eq!(eof.rises(), 1);
    assert_eq!(b.output(2048), hex(C3.1).repeat(128));
    assert_eq!(irq.rises(), 1);
    aes.regs.write(S3_DMA_EXIT, 0, !0);
    aes.regs.write(S3_INT_CLR, 0, !0);
    assert_eq!(aes.peek(S3_STATE), 2);
    assert_eq!(aes.peek(S3_INT_CLR), 0);
    assert!(irq.high());

    let restored = Aes::for_chip(Chip::Esp32S3);
    let after = Probe::new();
    restored.connect("irq", probe_wire(&after)).unwrap();
    snapshot_round_trip(&aes, &restored, CLASS_NAME, STATE_VERSION);
    assert!(after.high());
    restored.regs.write(S3_INT_CLR, 1, !0);
    assert!(!after.high());
    assert_eq!(restored.peek(S3_STATE), 2);
    restored.regs.write(S3_DMA_EXIT, 1, !0);
    assert_eq!(restored.peek(S3_STATE), 0);
    aes.reset(ResetKind::Cold);
    assert!(!irq.high());
    assert_eq!(aes.peek(S3_STATE), 0);
}

#[test]
fn s3_dma_requires_valid_modes_and_both_lists() {
    let b = Board::new(6);
    let aes = dma_aes(&b);
    let irq = Probe::new();
    aes.connect("irq", probe_wire(&irq)).unwrap();
    aes.regs.write(S3_INT_ENA, 1, !0);
    aes.regs.write(S3_BLOCK_NUM, 1, !0);
    b.tx(&[&[0; 16]]);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert!(b.dma.link().tx_armed(Peripheral::AES));
    b.rx(16);
    aes.regs.write(S3_BLOCK_MODE, 6, !0);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert!(b.dma.link().tx_armed(Peripheral::AES));
    aes.regs.write(S3_BLOCK_MODE, 0, !0);
    aes.regs.write(S3_BLOCK_NUM, u32::MAX, !0);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert!(b.dma.link().tx_armed(Peripheral::AES));
    aes.regs.write(S3_BLOCK_NUM, 1, !0);
    b.tx(&[&[0; 15]]);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert!(b.dma.link().rx_armed(Peripheral::AES));
    b.tx(&[&[0; 16]]);
    b.rx(8);
    aes.regs.write(S3_TRIGGER, 1, !0);
    assert_eq!(aes.peek(S3_STATE), 0);
    assert_eq!(irq.rises(), 0);
}
