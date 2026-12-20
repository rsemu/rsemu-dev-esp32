use super::*;

#[test]
fn analog_i2c_fields() {
    assert_eq!(field_mask(7, 0), 0xff);
    assert_eq!(field_mask(5, 4), 0x30);
    assert_eq!(field_mask(3, 4), 0);
}

#[test]
fn the_s3_rs_encoder_shifts_an_impulse_from_each_end_of_the_block() {
    let mut block = [0; 32];
    assert_eq!(efuse_parity(&block), [0; 12]);

    // A one in the final byte loads each tap once. Compare with the
    // exponents in the TRM's shift register, from DFF1 to DFF12.
    block[31] = 1;
    let taps = [102, 43, 98, 121, 187, 113, 198, 143, 131, 87, 157, 66];
    let expected = taps.map(|n| {
        let mut v = 1u16;
        for _ in 0..n {
            v <<= 1;
            if v >= 256 {
                v ^= 0x11d;
            }
        }
        v as u8
    });
    assert_eq!(efuse_parity(&block), expected);

    // With the first byte set, the remainder is x^43 mod g(x).
    block[31] = 0;
    block[0] = 1;
    assert_eq!(
        efuse_parity(&block),
        [
            0xe1, 0x0f, 0x62, 0x6e, 0xaf, 0xec, 0xc5, 0xfb, 0xc6, 0xe0, 0x97, 0x2f
        ]
    );
}
