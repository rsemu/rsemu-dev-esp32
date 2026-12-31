use super::*;

#[test]
fn an_image_round_trips_through_the_parser() {
    let img = build_image(
        9,
        0x4037_8000,
        &[
            (0x3fc8_8000, alloc::vec![1, 2, 3]),
            (0x4037_8000, alloc::vec![4; 8]),
        ],
    );
    let parsed = Image::parse(&img).unwrap();
    assert_eq!(parsed.entry, 0x4037_8000);
    assert_eq!(parsed.chip_id, 9);
    assert_eq!(parsed.segments.len(), 2);
    assert!(parsed.checksum_ok);
    assert_eq!(&img[parsed.segments[1].1..][..8], &[4; 8]);
    let mut bad = img.clone();
    bad[parsed.segments[0].1] ^= 1;
    assert!(!Image::parse(&bad).unwrap().checksum_ok);
    assert!(Image::parse(&[0; 24]).is_err());
}

#[test]
fn the_stand_in_has_its_vectors_and_the_one_rom_function() {
    let rom = stand_in(ESP32, None);
    let word = |at: usize| u32::from_le_bytes([rom[at], rom[at + 1], rom[at + 2], 0]);
    assert_eq!(word(0x400), J_SELF, "the reset vector parks");
    assert_eq!(word(0x000), s32e(0, 5, -16));
    let f = (ESP32.set_boot_addr - 0x4000_0000) as usize;
    assert_eq!(word(f), entry(1, 32));
    assert_eq!(
        u32::from_le_bytes(rom[f - 4..f].try_into().unwrap()),
        0x3ff0_0038,
        "DPORT_APPCPU_CTRL_D"
    );
    // l32r a3 at f+3 reaches f-4.
    assert_eq!(
        word(f + 3),
        l32r(3, ESP32.set_boot_addr + 3, ESP32.set_boot_addr - 4)
    );
}

#[test]
fn the_encodings_match_the_manual() {
    // From the xtensa core's own assembler (`rsemu_cpu_xtensa::asm`), spelt
    // out: `entry a1, 32`, `wsr.ps a2`, `l32i a3, a3, 0`, `s32i a2, a3,
    // 0`, `callx4 a3`.
    assert_eq!(entry(1, 32), 0x004136);
    assert_eq!(wsr_ps(2), 0x13e620);
    assert_eq!(l32i(3, 3, 0), 0x002332);
    assert_eq!(s32i(2, 3, 0), 0x006322);
    assert_eq!(callx4(3), 0x0003d0);
}

#[test]
fn flash_segments_map_to_their_pages_on_both_cpu_tables() {
    assert_eq!(
        mmu_entries(Chip::Esp32, 0x400d_0000, 1),
        [(77, 1), (2048 + 77, 1)]
    );
    assert_eq!(
        mmu_entries(Chip::Esp32, 0x3f40_0000, 2),
        [(0, 2), (2048, 2)]
    );
    assert_eq!(mmu_entries(Chip::Esp32S3, 0x4201_0000, 3), [(1, 3)]);
    assert!(flash_mapped(Chip::Esp32S3, 0x3c00_0020));
    assert!(!flash_mapped(Chip::Esp32, 0x4008_0000));
}

#[test]
fn probing_a_flash_slot_reads_only_the_units_needed_by_the_image() {
    let data = build_image(
        0,
        0x4008_0000,
        &[
            (0x4008_0000, alloc::vec![1; 93]),
            (0x3ffb_0000, alloc::vec![2; 4200]),
        ],
    );
    let mut source = FlashImage {
        bytes: Vec::new(),
        limit: 16 << 20,
        read: |at: usize, out: &mut [u8]| {
            let n = out.len().min(data.len() - at);
            out[..n].copy_from_slice(&data[at..at + n]);
            Ok(())
        },
    };
    assert_eq!(
        Image::decode(&mut source).unwrap(),
        Image::parse(&data).unwrap()
    );
    assert_eq!(source.bytes.len(), data.len().next_multiple_of(128));

    // No slot, a truncated segment, and a segment that would wrap on wasm32.
    let mut blank = FlashImage {
        bytes: Vec::new(),
        limit: 16 << 20,
        read: |_: usize, out: &mut [u8]| {
            out.fill(0xff);
            Ok(())
        },
    };
    assert!(Image::decode(&mut blank).is_err());
    assert_eq!(blank.bytes.len(), 128);
    assert!(Image::parse(&data[..127]).is_err());
    let mut malformed = data;
    malformed[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Image::parse(&malformed).is_err());
}

#[test]
fn boot_chunks_accept_v1_and_only_replace_the_page_on_a_complete_load() {
    use rsemu_core::state::{Migrations, StateReader};

    let boot = Boot::new(&Props::new().with_hosts(Arc::default())).unwrap();
    let page = &boot.inner.trampoline;
    let pattern = [0x55; TRAMPOLINE_LEN as usize];
    page.write_at(0, &pattern).unwrap();
    let bytes = crate::testutil::snapshot(&boot, CLASS_NAME, 1);
    let state = StateReader::new(&bytes).unwrap();
    let chunk = state.load("d", CLASS_NAME, 1, &Migrations::new()).unwrap();
    let saved = chunk.data();
    assert_eq!(&saved[..4], &2u32.to_le_bytes());
    let end = 4 + pattern.len();
    assert_eq!(&saved[4..end], &pattern);

    let changed = [0xaa; TRAMPOLINE_LEN as usize];
    page.write_at(0, &changed).unwrap();
    let mut old = 1u32.to_le_bytes().to_vec();
    old.extend_from_slice(&saved[end..]);
    let mut reader = ChunkReader::new(&old);
    boot.load(&mut reader).unwrap();
    reader.end().unwrap();
    for n in [0, end - 1, end, saved.len() - 1] {
        assert!(boot.load(&mut ChunkReader::new(&saved[..n])).is_err());
    }
    let mut bad_flag = saved.to_vec();
    bad_flag[end] = 2;
    assert!(boot.load(&mut ChunkReader::new(&bad_flag)).is_err());
    let mut got = [0; TRAMPOLINE_LEN as usize];
    page.read_at(0, &mut got).unwrap();
    assert_eq!(got, changed);
    boot.load(&mut chunk.reader()).unwrap();
    page.read_at(0, &mut got).unwrap();
    assert_eq!(got, pattern);
}
