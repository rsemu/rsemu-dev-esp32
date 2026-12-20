use super::*;

#[test]
fn esp32_flash_interoperability() {
    // Espressif espsecure.py v4.9.0 encrypt_flash_data, invoked as a
    // black box with bytes 00..1f as both key and data, config 0xf.
    let key = core::array::from_fn(|i| i as u8);
    for (address, expected) in [
        (
            0,
            0x12a1ca1afd2e84819588f76945e0f107u128,
            0x108c61e2db61a4ab5b13f5356eebfe15u128,
        ),
        (
            0x123460,
            0x60e79c1d6692681177e073af448c107eu128,
            0x4c882201471393e656452892a7c5f751u128,
        ),
        (
            0xabcdc0,
            0xedf91d9a1e671dbf63b845dfd920601cu128,
            0x6ad3ad9b652ec33c251a3b178343d11cu128,
        ),
    ]
    .map(|(a, hi, lo)| (a, [hi.to_be_bytes(), lo.to_be_bytes()].concat()))
    {
        let mut data = key;
        transform(&key, address, &mut data, true);
        assert_eq!(data.as_slice(), expected, "address {address:#x}");
        transform(&key, address, &mut data, false);
        assert_eq!(data, key);
    }
}
