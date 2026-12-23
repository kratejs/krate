//! MD5, for the list of files in a Debian package, whose format asks for it.
//! Nothing here depends on it being safe.

const SHIFTS: [[u32; 4]; 4] = [
    [7, 12, 17, 22],
    [5, 9, 14, 20],
    [4, 11, 16, 23],
    [6, 10, 15, 21],
];

fn block(state: &mut [u32; 4], block: &[u8]) {
    let word = |i: usize| {
        let at = i * 4;
        u32::from_le_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]])
    };
    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64_usize {
        let (mix, from) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        // The table of the format is made of sines.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let sine = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
        let sum = a
            .wrapping_add(mix)
            .wrapping_add(sine)
            .wrapping_add(word(from));
        let next = b.wrapping_add(sum.rotate_left(SHIFTS[i / 16][i % 4]));
        (a, d, c, b) = (d, c, b, next);
    }
    for (s, n) in state.iter_mut().zip([a, b, c, d]) {
        *s = s.wrapping_add(n);
    }
}

pub fn digest(data: &[u8]) -> [u8; 16] {
    let mut state = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let whole = data.len() / 64 * 64;
    let mut end = data[whole..].to_vec();
    end.push(0x80);
    while end.len() % 64 != 56 {
        end.push(0);
    }
    end.extend((data.len() as u64).wrapping_mul(8).to_le_bytes());
    for chunk in data[..whole].chunks(64).chain(end.chunks(64)) {
        block(&mut state, chunk);
    }
    let mut out = [0; 16];
    for (to, n) in out.chunks_mut(4).zip(state) {
        to.copy_from_slice(&n.to_le_bytes());
    }
    out
}

pub fn hex(data: &[u8]) -> String {
    digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::hex;

    #[test]
    fn known_digests() {
        assert_eq!(hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(&[b'a'; 1000]), "cabe45dcc9ae5b66ba86600cca6b8ba8");
        for n in [55, 56, 63, 64, 65] {
            assert_eq!(hex(&vec![0; n]).len(), 32);
        }
    }
}
