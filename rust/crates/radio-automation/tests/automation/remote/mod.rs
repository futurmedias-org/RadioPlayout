mod console_framing_tests;
mod console_learning_tests;
mod console_mapping_tests;
mod console_message_tests;
mod dhd_rm2200d_device_tests;

use radio_automation::remote::console_hex;

/// `[len][0][id x4][data x8][0][0]`, comme le tunnel CAN des consoles DHD.
fn block(len: u8, id: u32, data: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 16];
    b[0] = len;
    b[2..6].copy_from_slice(&id.to_be_bytes());
    b[6..6 + data.len()].copy_from_slice(data);
    b
}

fn hex(text: &str) -> Vec<u8> {
    console_hex::parse(text).unwrap()
}
