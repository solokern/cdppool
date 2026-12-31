//! SHA-1, which the WebSocket handshake uses to tell a server from an echo. Nothing here relies on
//! it for security.

#![forbid(unsafe_code)]

pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state = [
        0x6745_2301u32,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    let bits = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    message.resize(message.len().next_multiple_of(64), 0);
    if message.len() - data.len() < 9 {
        message.resize(message.len() + 64, 0);
    }
    message.truncate(message.len() - 8);
    message.extend(bits.to_be_bytes());
    for block in message.as_chunks().0 {
        compress(&mut state, block);
    }
    let mut out = [0; 20];
    for (bytes, word) in out.as_chunks_mut().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    out
}

fn compress(state: &mut [u32; 5], block: &[u8; 64]) {
    // The last 16 words are all that the next one depends on.
    let mut words = [0u32; 16];
    for (word, bytes) in words.iter_mut().zip(block.as_chunks().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    let mut now = *state;
    for round in 0..80 {
        let [v0, v1, v2, v3, v4] = now;
        let (mix, constant) = match round {
            0..20 => ((v1 & v2) | (!v1 & v3), 0x5a82_7999),
            20..40 => (v1 ^ v2 ^ v3, 0x6ed9_eba1),
            40..60 => ((v1 & v2) | (v1 & v3) | (v2 & v3), 0x8f1b_bcdc),
            _ => (v1 ^ v2 ^ v3, 0xca62_c1d6),
        };
        let [word, _, w2, _, _, _, _, _, w8, _, _, _, _, w13, _, _] = words;
        let next = [v0.rotate_left(5), mix, v4, constant, word];
        let next = next.into_iter().fold(0, u32::wrapping_add);
        now = [next, v0, v1.rotate_left(30), v2, v3];
        words.rotate_left(1);
        words[15] = (word ^ w2 ^ w8 ^ w13).rotate_left(1);
    }
    for (sum, value) in state.iter_mut().zip(now) {
        *sum = sum.wrapping_add(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    fn hex(data: &[u8]) -> String {
        sha1(data).iter().fold(String::new(), |mut out, byte| {
            write!(out, "{byte:02x}").unwrap();
            out
        })
    }

    #[test]
    fn the_examples_of_the_standard() {
        assert_eq!(hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(hex(long), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(
            hex(&vec![b'a'; 1_000_000]),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }
}
