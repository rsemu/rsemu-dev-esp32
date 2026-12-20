use super::*;
use crate::testutil::{Probe, dma::Board, probe_wire, snapshot_round_trip};
use alloc::vec::Vec;

/// FIPS 180-4 padding of `msg`, for a `block`-byte algorithm.
fn pad(msg: &[u8], block: usize) -> Vec<u8> {
    let len_field = block / 8;
    let mut m = msg.to_vec();
    m.push(0x80);
    while m.len() % block != block - len_field {
        m.push(0);
    }
    let bits = (msg.len() as u128) * 8;
    m.extend_from_slice(&bits.to_be_bytes()[16 - len_field..]);
    m
}

/// Hash `msg` on an ESP32 with control group `group`, returning the
/// digest as bytes.
fn esp32_hash(sha: &Sha, group: u32, msg: &[u8], out_words: usize) -> Vec<u8> {
    let wide = group >= 2;
    let blk = if wide { 128 } else { 64 };
    let ctl = ESP32_SHA1_START + 0x10 * group;
    for (n, chunk) in pad(msg, blk).chunks(blk).enumerate() {
        for (i, w) in chunk.chunks(4).enumerate() {
            let v = u32::from_be_bytes([w[0], w[1], w[2], w[3]]);
            sha.regs.write(ESP32_TEXT + 4 * i as u32, v, !0);
        }
        let op = if n == 0 { 0 } else { 4 };
        sha.regs.write(ctl + op, 1, !0);
        assert_eq!(sha.peek(ctl + 0xc), 0, "never busy");
    }
    sha.regs.write(ctl + 8, 1, !0);
    (0..out_words)
        .flat_map(|i| sha.peek(ESP32_TEXT + 4 * i as u32).to_be_bytes())
        .collect()
}

/// Hash `msg` on an S3 in `mode`, returning `SHA_H` as bytes.
fn s3_hash(sha: &Sha, mode: u32, msg: &[u8], out_bytes: usize) -> Vec<u8> {
    let blk = if Alg::from_mode(mode).wide() { 128 } else { 64 };
    sha.regs.write(S3_MODE, mode, !0);
    for (n, chunk) in pad(msg, blk).chunks(blk).enumerate() {
        for (i, w) in chunk.chunks(4).enumerate() {
            let v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            sha.regs.write(S3_M + 4 * i as u32, v, !0);
        }
        let reg = if n == 0 && mode != 7 {
            S3_START
        } else {
            S3_CONTINUE
        };
        sha.regs.write(reg, 1, !0);
    }
    digest(sha, out_bytes)
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

const ABC: &[u8] = b"abc";
const TWO_BLOCK: &[u8] = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
const TWO_BLOCK_WIDE: &[u8] = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";

#[test]
fn esp32_matches_the_fips_180_examples() {
    let sha = Sha::for_chip(Chip::Esp32);
    // FIPS 180-4 examples (NIST CSRC "SHA_All" example values).
    assert_eq!(
        esp32_hash(&sha, 0, ABC, 5),
        hex("a9993e364706816aba3e25717850c26c9cd0d89d")
    );
    assert_eq!(
        esp32_hash(&sha, 1, TWO_BLOCK, 8),
        hex("248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
    );
    assert_eq!(
        esp32_hash(&sha, 2, ABC, 12),
        hex(
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed\
                 8086072ba1e7cc2358baeca134c825a7"
        )
    );
    assert_eq!(
        esp32_hash(&sha, 3, TWO_BLOCK_WIDE, 16),
        hex(
            "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018\
                 501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909"
        )
    );
}

#[test]
fn esp32_engines_are_independent() {
    let sha = Sha::for_chip(Chip::Esp32);
    // Start a SHA-256, run a whole SHA-1 in between, finish the SHA-256.
    let long: Vec<u8> = (0..200u32).map(|i| i as u8).collect();
    let padded = pad(&long, 64);
    let write_block = |chunk: &[u8]| {
        for (i, w) in chunk.chunks(4).enumerate() {
            let v = u32::from_be_bytes([w[0], w[1], w[2], w[3]]);
            sha.regs.write(4 * i as u32, v, !0);
        }
    };
    write_block(&padded[..64]);
    sha.regs.write(0x90, 1, !0);
    let one = esp32_hash(&sha, 0, ABC, 5);
    assert_eq!(one, purecrypto::hash::sha1(ABC));
    for chunk in padded[64..].chunks(64) {
        write_block(chunk);
        sha.regs.write(0x94, 1, !0);
    }
    sha.regs.write(0x98, 1, !0);
    let got: Vec<u8> = (0..8).flat_map(|i| sha.peek(4 * i).to_be_bytes()).collect();
    assert_eq!(got, purecrypto::hash::sha256(&long));
}

#[test]
fn s3_matches_purecrypto_in_every_fixed_mode() {
    use purecrypto::hash as h;
    let sha = Sha::for_chip(Chip::Esp32S3);
    let msg: Vec<u8> = (0..300u32).map(|i| (i * 7) as u8).collect();
    assert_eq!(s3_hash(&sha, 0, &msg, 20), h::sha1(&msg));
    assert_eq!(s3_hash(&sha, 1, &msg, 28), h::sha224(&msg));
    assert_eq!(s3_hash(&sha, 2, &msg, 32), h::sha256(&msg));
    assert_eq!(s3_hash(&sha, 3, &msg, 48), h::sha384(&msg));
    assert_eq!(s3_hash(&sha, 4, &msg, 64), h::sha512(&msg));
    assert_eq!(s3_hash(&sha, 5, &msg, 28), h::sha512_224(&msg));
    assert_eq!(s3_hash(&sha, 6, &msg, 32), h::sha512_256(&msg));
    assert_eq!(
        s3_hash(&sha, 2, ABC, 32),
        hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
}

/// The `t_string`/`t_length` pair for t, per §18.4.1.3.
fn t_regs(t: u32) -> (u32, u32) {
    let digits: Vec<u8> = alloc::format!("{t}").into_bytes();
    let mut s = [0u8; 4];
    s[..digits.len()].copy_from_slice(&digits);
    s[digits.len()] = 0x80;
    (u32::from_be_bytes(s), 64 + 8 * digits.len() as u32)
}

#[test]
fn s3_sha512_t_derives_the_standard_initial_values() {
    let sha = Sha::for_chip(Chip::Esp32S3);
    // The TRM's own examples of t_string.
    assert_eq!(t_regs(8), (0x3880_0000, 0x48));
    assert_eq!(t_regs(56), (0x3536_8000, 0x50));
    assert_eq!(t_regs(231), (0x3233_3180, 0x58));
    // t = 224 and 256 must yield FIPS 180-4's §5.3.6 constants.
    for (t, alg) in [(224, Alg::Sha512_224), (256, Alg::Sha512_256)] {
        let (string, len) = t_regs(t);
        sha.regs.write(S3_MODE, 7, !0);
        sha.regs.write(S3_T_STRING, string, !0);
        sha.regs.write(S3_T_LENGTH, len, !0);
        sha.regs.write(S3_START, 1, !0);
        assert_eq!(sha.regs.state.lock().s3_state(Alg::Sha512T), alg.iv());
    }
    // And a whole SHA-512/256 through mode 7 matches mode 6.
    let (string, len) = t_regs(256);
    sha.regs.write(S3_T_STRING, string, !0);
    sha.regs.write(S3_T_LENGTH, len, !0);
    sha.regs.write(S3_MODE, 7, !0);
    sha.regs.write(S3_START, 1, !0);
    let got = s3_hash(&sha, 7, ABC, 32);
    assert_eq!(got, purecrypto::hash::sha512_256(ABC));
}

#[test]
fn s3_registers_reset_and_store() {
    let sha = Sha::for_chip(Chip::Esp32S3);
    let irq = Probe::new();
    sha.connect("irq", probe_wire(&irq)).unwrap();
    sha.announce("");
    assert_eq!(sha.peek(S3_DATE), S3_DATE_RESET);
    assert_eq!(sha.peek(S3_BUSY), 0);
    sha.regs.write(S3_MODE, 0xff, 0xff);
    assert_eq!(sha.peek(S3_MODE), 7);
    // Narrow writes merge into the word.
    sha.regs.write(S3_M, 0xab00, 0xff00);
    assert_eq!(sha.peek(S3_M), 0xab00);
    // No blocks programmed, so no DMA and no completion.
    sha.regs.write(S3_INT_ENA, 1, !0);
    sha.regs.write(S3_DMA_START, 1, !0);
    assert!(!irq.high());
    assert_eq!(sha.peek(S3_H), 0);
}

#[test]
fn esp32_writes_past_the_control_groups_do_nothing() {
    let sha = Sha::for_chip(Chip::Esp32);
    for off in (0xc0..0x100).step_by(4) {
        sha.regs.write(off, 1, !0);
    }
    assert_eq!(sha.peek(0xc0), 0);
}

#[test]
fn a_snapshot_round_trips() {
    for chip in [Chip::Esp32, Chip::Esp32S3] {
        let sha = Sha::for_chip(chip);
        for i in 0..32 {
            sha.regs
                .write(0x80 * u32::from(chip == Chip::Esp32S3) + 4 * i, i, !0);
        }
        if chip == Chip::Esp32 {
            sha.regs.write(0xb0, 1, !0);
        } else {
            sha.regs.write(S3_MODE, 4, !0);
            sha.regs.write(S3_START, 1, !0);
        }
        let restored = Sha::for_chip(chip);
        snapshot_round_trip(&sha, &restored, CLASS_NAME, STATE_VERSION);
        let want = sha.regs.state.lock().clone();
        assert_eq!(*restored.regs.state.lock(), want);
    }
}

fn dma_sha(b: &Board, mode: u32) -> Sha {
    let sha = Sha::build(Chip::Esp32S3, Arc::clone(b.dma.link()));
    sha.regs.write(S3_MODE, mode, !0);
    sha
}

fn digest(sha: &Sha, bytes: usize) -> Vec<u8> {
    (0..16)
        .flat_map(|i| sha.peek(S3_H + 4 * i).to_le_bytes())
        .take(bytes)
        .collect()
}

#[test]
fn s3_dma_hashes_multiple_blocks_in_all_modes() {
    use purecrypto::hash as h;

    let msg: Vec<u8> = (0..3000).map(|i| (i * 7) as u8).collect();
    for (mode, expected) in [
        (0, h::sha1(&msg).to_vec()),
        (1, h::sha224(&msg).to_vec()),
        (2, h::sha256(&msg).to_vec()),
        (3, h::sha384(&msg).to_vec()),
        (4, h::sha512(&msg).to_vec()),
        (5, h::sha512_224(&msg).to_vec()),
        (6, h::sha512_256(&msg).to_vec()),
        (7, h::sha512_256(&msg).to_vec()),
    ] {
        let b = Board::new(7);
        let sha = dma_sha(&b, mode);
        let irq = Probe::new();
        sha.connect("irq", probe_wire(&irq)).unwrap();
        let size = if mode < 3 { 64 } else { 128 };
        let padded = pad(&msg, size);
        b.tx(&[&padded[..37], &padded[37..]]);
        sha.regs.write(S3_M, 0xfeed_cafe, !0);
        sha.regs.write(S3_H, 0x1234, !0);
        sha.regs
            .write(S3_DMA_BLOCK_NUM, (padded.len() / size) as u32, !0);
        if mode == 7 {
            // TRM §18.4.2.2 SHA-512/t starts with a Typical-mode IV calculation.
            let (string, len) = t_regs(256);
            sha.regs.write(S3_T_STRING, string, !0);
            sha.regs.write(S3_T_LENGTH, len, !0);
            sha.regs.write(S3_START, 1, !0);
            sha.regs.write(S3_DMA_CONTINUE, 1, !0);
        } else {
            sha.regs.write(S3_DMA_START, 1, !0);
        }
        assert_eq!(digest(&sha, expected.len()), expected, "SHA_MODE {mode}");
        assert_eq!(sha.peek(S3_M), 0xfeed_cafe, "DMA leaves SHA_M alone");
        assert_eq!(sha.peek(S3_BUSY), 0);
        assert!(!b.dma.link().tx_armed(Peripheral::SHA));
        sha.regs.write(S3_INT_ENA, 1, !0);
        assert_eq!(
            irq.rises(),
            0,
            "completion happened with interrupts disabled"
        );
    }
}

#[test]
fn s3_dma_continues_from_software_restored_h() {
    // NIST SHA-256 and SHA-512 two-block examples. The first transfer
    // must consume just one block even when the descriptor offers both.
    for (mode, msg, size, expected) in [
        (
            2,
            TWO_BLOCK,
            64,
            hex("248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"),
        ),
        (
            4,
            TWO_BLOCK_WIDE,
            128,
            hex(
                "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018\
                 501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909",
            ),
        ),
    ] {
        let b = Board::new(7);
        let sha = dma_sha(&b, mode);
        b.tx(&[&pad(msg, size)]);
        sha.regs.write(S3_DMA_BLOCK_NUM, 0x41, !0);
        assert_eq!(sha.peek(S3_DMA_BLOCK_NUM), 1);
        sha.regs.write(S3_DMA_START, 1, !0);
        assert!(b.dma.link().tx_armed(Peripheral::SHA));
        let saved: [u32; 16] = ::core::array::from_fn(|i| sha.peek(S3_H + 4 * i as u32));
        sha.reset(ResetKind::Warm);
        sha.regs.write(S3_MODE, mode, !0);
        for (i, word) in saved.into_iter().enumerate() {
            sha.regs.write(S3_H + 4 * i as u32, word, !0);
        }
        sha.regs.write(S3_DMA_BLOCK_NUM, 1, !0);
        sha.regs.write(S3_DMA_CONTINUE, 1, !0);
        assert!(!b.dma.link().tx_armed(Peripheral::SHA));
        assert_eq!(digest(&sha, expected.len()), expected);
    }
}

#[test]
fn s3_dma_busy_at_eof_and_pending_irq_after_restore() {
    let b = Board::new(7);
    let sha = dma_sha(&b, 0);
    let irq = Probe::new();
    sha.connect("irq", probe_wire(&irq)).unwrap();
    let regs = Arc::clone(&sha.regs);
    let observed = Arc::clone(&irq);
    let eof = b.on_eof(move || {
        assert_eq!(regs.read(S3_BUSY, false), 1);
        assert!(!observed.high());
    });
    b.tx(&[&pad(ABC, 64)]);
    sha.regs.write(S3_INT_ENA, 1, !0);
    sha.regs.write(S3_DMA_BLOCK_NUM, 1, !0);
    sha.regs.write(S3_DMA_START, 1, !0);
    assert_eq!(eof.rises(), 1);
    assert_eq!(sha.peek(S3_BUSY), 0);
    assert_eq!(
        digest(&sha, 20),
        hex("a9993e364706816aba3e25717850c26c9cd0d89d")
    );
    assert_eq!(irq.rises(), 1);
    assert_eq!(sha.peek(S3_INT_CLEAR), 0);
    sha.regs.write(S3_INT_CLEAR, 0, !0);
    assert!(irq.high());
    let restored = Sha::for_chip(Chip::Esp32S3);
    let after = Probe::new();
    restored.connect("irq", probe_wire(&after)).unwrap();
    snapshot_round_trip(&sha, &restored, CLASS_NAME, STATE_VERSION);
    assert!(after.high());
    assert_eq!(digest(&restored, 20), digest(&sha, 20));
    restored.regs.write(S3_INT_CLEAR, 1, !0);
    assert!(!after.high());
    sha.reset(ResetKind::Cold);
    assert!(!irq.high());
    assert_eq!(sha.peek(S3_H), 0);
}

#[test]
fn s3_dma_short_or_missing_input_never_commits_a_partial_digest() {
    let b = Board::new(7);
    let sha = dma_sha(&b, 2);
    let irq = Probe::new();
    sha.connect("irq", probe_wire(&irq)).unwrap();
    sha.regs.write(S3_INT_ENA, 1, !0);
    sha.regs.write(S3_H, 0x1234, !0);
    sha.regs.write(S3_DMA_BLOCK_NUM, 2, !0);
    sha.regs.write(S3_DMA_START, 1, !0);
    assert_eq!(sha.peek(S3_BUSY), 0);
    assert_eq!(sha.peek(S3_H), 0x1234);
    b.tx(&[&[0; 127]]);
    sha.regs.write(S3_DMA_START, 1, !0);
    assert_eq!(sha.peek(S3_BUSY), 0);
    assert_eq!(sha.peek(S3_H), 0x1234);
    assert_eq!(irq.rises(), 0);
}
