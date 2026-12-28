//! QR codes for the dev server's network URL (Go's `internal/qr`): byte
//! mode, error correction level L, versions 1 to 10 (up to 271 bytes),
//! drawn with half blocks for a terminal.

/// A square QR symbol; `true` is a dark module.
pub type Matrix = Vec<Vec<bool>>;

/// The level L layout of one version: EC codewords per block, then
/// (blocks, data codewords) of the two groups.
#[derive(Clone, Copy)]
struct EcBlocks {
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
}

impl EcBlocks {
    const fn new(ec: usize, g1b: usize, g1d: usize, g2b: usize, g2d: usize) -> EcBlocks {
        EcBlocks {
            ec_per_block: ec,
            g1_blocks: g1b,
            g1_data: g1d,
            g2_blocks: g2b,
            g2_data: g2d,
        }
    }

    fn data_codewords(self) -> usize {
        self.g1_blocks * self.g1_data + self.g2_blocks * self.g2_data
    }
}

const VERSIONS: [EcBlocks; 10] = [
    EcBlocks::new(7, 1, 19, 0, 0),
    EcBlocks::new(10, 1, 34, 0, 0),
    EcBlocks::new(15, 1, 55, 0, 0),
    EcBlocks::new(20, 1, 80, 0, 0),
    EcBlocks::new(26, 1, 108, 0, 0),
    EcBlocks::new(18, 2, 68, 0, 0),
    EcBlocks::new(20, 2, 78, 0, 0),
    EcBlocks::new(24, 2, 97, 0, 0),
    EcBlocks::new(30, 2, 116, 0, 0),
    EcBlocks::new(18, 2, 68, 2, 69),
];

const ALIGNMENT: [&[usize]; 10] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
];

/// The QR symbol for `text`, or `None` when it does not fit version 10.
pub fn encode(text: &str) -> Option<Matrix> {
    let data = text.as_bytes();
    let version = (1..=VERSIONS.len()).find(|&v| {
        let count_bits = if v >= 10 { 16 } else { 8 };
        4 + count_bits + 8 * data.len() <= 8 * VERSIONS[v - 1].data_codewords()
    })?;
    let info = VERSIONS[version - 1];
    let codewords = interleave(&data_codewords(data, version, info.data_codewords()), info);
    let mut b = Builder::new(17 + 4 * version, version);
    b.draw_function_patterns();
    b.place_data(&codewords);
    (0..8).map(|mask| b.with_mask(mask)).min_by_key(penalty)
}

/// The byte mode header, the data, the terminator and the pad bytes, in
/// exactly `total` codewords.
fn data_codewords(data: &[u8], version: usize, total: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::with_capacity(total * 8);
    let mut put = |v: usize, n: usize| {
        for i in (0..n).rev() {
            bits.push(v >> i & 1 == 1);
        }
    };
    put(0b0100, 4);
    put(data.len(), if version >= 10 { 16 } else { 8 });
    for &b in data {
        put(b as usize, 8);
    }
    let capacity = total * 8;
    for _ in 0..4 {
        if bits.len() >= capacity {
            break;
        }
        bits.push(false);
    }
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut out: Vec<u8> = bits
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |b, &bit| b << 1 | bit as u8))
        .collect();
    let mut pad = 0xEC;
    while out.len() < total {
        out.push(pad);
        pad ^= 0xEC ^ 0x11;
    }
    out
}

/// Splits the data into blocks, appends each block's error correction
/// codewords and interleaves them in the standard's order.
fn interleave(data: &[u8], info: EcBlocks) -> Vec<u8> {
    let mut blocks: Vec<&[u8]> = Vec::new();
    let mut pos = 0;
    let sizes = std::iter::repeat_n(info.g1_data, info.g1_blocks)
        .chain(std::iter::repeat_n(info.g2_data, info.g2_blocks));
    for n in sizes {
        blocks.push(&data[pos..pos + n]);
        pos += n;
    }
    let ecs: Vec<Vec<u8>> = blocks
        .iter()
        .map(|b| reed_solomon(b, info.ec_per_block))
        .collect();
    let longest = if info.g2_blocks > 0 {
        info.g2_data
    } else {
        info.g1_data
    };
    let mut out = Vec::new();
    for i in 0..longest {
        out.extend(blocks.iter().filter_map(|b| b.get(i)));
    }
    for i in 0..info.ec_per_block {
        out.extend(ecs.iter().map(|e| e[i]));
    }
    out
}

struct Gf {
    exp: [u8; 512],
    log: [usize; 256],
}

fn gf() -> &'static Gf {
    static GF: std::sync::OnceLock<Gf> = std::sync::OnceLock::new();
    GF.get_or_init(|| {
        let mut g = Gf {
            exp: [0; 512],
            log: [0; 256],
        };
        let mut x: usize = 1;
        for i in 0..255 {
            g.exp[i] = x as u8;
            g.log[x] = i;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11D;
            }
        }
        for i in 255..512 {
            g.exp[i] = g.exp[i - 255];
        }
        g
    })
}

fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let g = gf();
    g.exp[g.log[a as usize] + g.log[b as usize]]
}

/// The `n` error correction codewords for `data`.
fn reed_solomon(data: &[u8], n: usize) -> Vec<u8> {
    // The generator: the product of (x - alpha^i) for i below n.
    let mut generator = vec![1u8];
    for i in 0..n {
        let mut next = vec![0u8; generator.len() + 1];
        for (j, &c) in generator.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= gf_mul(c, gf().exp[i]);
        }
        generator = next;
    }
    let mut rem = vec![0u8; n];
    for &d in data {
        let factor = d ^ rem[0];
        rem.rotate_left(1);
        rem[n - 1] = 0;
        for i in 0..n {
            rem[i] ^= gf_mul(generator[i + 1], factor);
        }
    }
    rem
}

/// Lays out the function patterns and the data modules.
struct Builder {
    size: usize,
    version: usize,
    dark: Matrix,
    /// True where a module is not data.
    function: Matrix,
}

impl Builder {
    fn new(size: usize, version: usize) -> Builder {
        Builder {
            size,
            version,
            dark: vec![vec![false; size]; size],
            function: vec![vec![false; size]; size],
        }
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.dark[y][x] = dark;
        self.function[y][x] = true;
    }

    fn draw_function_patterns(&mut self) {
        for i in 0..self.size {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        self.finder(3, 3);
        self.finder(self.size - 4, 3);
        self.finder(3, self.size - 4);
        let centers = ALIGNMENT[self.version - 1];
        if let (Some(&first), Some(&last)) = (centers.first(), centers.last()) {
            for &cy in centers {
                for &cx in centers {
                    if (cx == first && cy == first)
                        || (cx == first && cy == last)
                        || (cx == last && cy == first)
                    {
                        continue;
                    }
                    self.alignment(cx, cy);
                }
            }
        }
        self.reserve_format();
        if self.version >= 7 {
            self.draw_version();
        }
    }

    /// A finder pattern and its separator, centred on (cx, cy).
    fn finder(&mut self, cx: usize, cy: usize) {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                if x < 0 || y < 0 || x >= self.size as i32 || y >= self.size as i32 {
                    continue;
                }
                let dist = dx.abs().max(dy.abs());
                self.set(x as usize, y as usize, dist != 2 && dist != 4);
            }
        }
    }

    fn alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                let (x, y) = ((cx as i32 + dx) as usize, (cy as i32 + dy) as usize);
                self.set(x, y, dx.abs().max(dy.abs()) != 1);
            }
        }
    }

    fn reserve_format(&mut self) {
        for i in 0..9 {
            if i != 6 {
                self.function[8][i] = true;
                self.function[i][8] = true;
            }
        }
        for i in 0..8 {
            self.function[8][self.size - 1 - i] = true;
            self.function[self.size - 1 - i][8] = true;
        }
        // The always-dark module.
        self.set(8, self.size - 8, true);
    }

    fn draw_version(&mut self) {
        let mut rem = self.version;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = self.version << 12 | rem;
        for i in 0..18 {
            let dark = bits >> i & 1 == 1;
            let (a, c) = (self.size - 11 + i % 3, i / 3);
            self.set(a, c, dark);
            self.set(c, a, dark);
        }
    }

    /// The codeword bits in zigzag order, skipping function modules; the
    /// remainder bits stay light.
    fn place_data(&mut self, codewords: &[u8]) {
        let mut i = 0;
        let mut right = self.size as i32 - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..self.size {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { self.size - 1 - vert } else { vert };
                    if self.function[y][x] || i >= codewords.len() * 8 {
                        continue;
                    }
                    self.dark[y][x] = codewords[i >> 3] >> (7 - (i & 7)) & 1 == 1;
                    i += 1;
                }
            }
            right -= 2;
        }
    }

    /// A copy with the mask and the format bits applied.
    fn with_mask(&self, mask: usize) -> Matrix {
        let mut grid = self.dark.clone();
        for (y, row) in grid.iter_mut().enumerate() {
            for (x, m) in row.iter_mut().enumerate() {
                if !self.function[y][x] && mask_bit(mask, x, y) {
                    *m = !*m;
                }
            }
        }
        // Format information: error correction level L (01) and the mask.
        let data = 0b01 << 3 | mask;
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = (data << 10 | rem) ^ 0x5412;
        let bit = |i: usize| bits >> i & 1 == 1;
        let n = self.size;
        for (i, row) in grid.iter_mut().enumerate().take(6) {
            row[8] = bit(i);
        }
        grid[7][8] = bit(6);
        grid[8][8] = bit(7);
        grid[8][7] = bit(8);
        for i in 9..15 {
            grid[8][14 - i] = bit(i);
        }
        for i in 0..8 {
            grid[8][n - 1 - i] = bit(i);
        }
        for i in 8..15 {
            grid[n - 15 + i][8] = bit(i);
        }
        grid[n - 8][8] = true;
        grid
    }
}

fn mask_bit(mask: usize, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (x + y).is_multiple_of(3),
        4 => (x / 3 + y / 2).is_multiple_of(2),
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3).is_multiple_of(2),
        _ => ((x + y) % 2 + x * y % 3).is_multiple_of(2),
    }
}

/// The standard's four penalty rules; the mask with the lowest score is
/// used (the first on a tie).
#[allow(clippy::needless_range_loop)]
fn penalty(g: &Matrix) -> usize {
    let n = g.len();
    let mut score = 0;
    let mut line = |get: &dyn Fn(usize) -> bool| {
        let mut run = 1;
        for i in 1..n {
            if get(i) == get(i - 1) {
                run += 1;
                continue;
            }
            if run >= 5 {
                score += run - 2;
            }
            run = 1;
        }
        if run >= 5 {
            score += run - 2;
        }
        // Finder-like 1:1:3:1:1 runs with four light modules on a side.
        for i in 0..(n + 1).saturating_sub(11) {
            if finder_like(get, i, false) || finder_like(get, i, true) {
                score += 40;
            }
        }
    };
    for row in g {
        line(&|i| row[i]);
    }
    for x in 0..n {
        line(&|i| g[i][x]);
    }
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            let v = g[y][x];
            if v == g[y][x + 1] && v == g[y + 1][x] && v == g[y + 1][x + 1] {
                score += 3;
            }
        }
    }
    let dark = g.iter().flatten().filter(|&&d| d).count();
    let k = (dark * 20).abs_diff(n * n * 10) / (n * n);
    score + k * 10
}

fn finder_like(get: &dyn Fn(usize) -> bool, i: usize, light_first: bool) -> bool {
    const PATTERN: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    (0..11).all(|j| {
        let want = if light_first {
            PATTERN[10 - j]
        } else {
            PATTERN[j]
        };
        get(i + j) == want
    })
}

/// The symbol in half blocks, two module rows per line, with a four
/// module quiet zone; print each line dark on light (`ansi_lines`).
pub fn lines(m: &Matrix) -> Vec<String> {
    const QUIET: usize = 4;
    let n = m.len();
    let at = |x: usize, y: usize| {
        x >= QUIET && y >= QUIET && x - QUIET < n && y - QUIET < n && m[y - QUIET][x - QUIET]
    };
    let total = n + 2 * QUIET;
    (0..total)
        .step_by(2)
        .map(|y| {
            (0..total)
                .map(|x| match (at(x, y), at(x, y + 1)) {
                    (true, true) => '\u{2588}',
                    (true, false) => '\u{2580}',
                    (false, true) => '\u{2584}',
                    (false, false) => ' ',
                })
                .collect()
        })
        .collect()
}

/// `lines` in black on white, whatever the terminal theme is.
pub fn ansi_lines(m: &Matrix) -> Vec<String> {
    lines(m)
        .into_iter()
        .map(|l| format!("\x1b[30;47m{l}\x1b[0m"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Go's `qr.Encode` for the same texts: each row as hex, four modules
    // a digit (padded on the right).
    const V2: (usize, &[&str]) = (
        25,
        &[
            "fe1cbf88264208ba08ae8ba8fae8bac22e88218a08feaabf80030000c7558c0a84dcf07e2535818c98c8775ae08e9030",
            "10b7dd55885f08a8865cfa0008b8a0fed6ac88290898ba7dfe0ba58358ba4842882c9b88fe93a48",
        ],
    );
    const V8: (usize, &[&str]) = (
        49,
        &[
            "feeccaaaacbf8829f722227a08ba2ddff775ae8ba4775d5552e8bad7ffeaa82e88299122222208feaaaaaaaabf800cc4",
            "22888000e6c333eaab7982d1330d555508e65eea5ddcde8c84c44888809053effcaaab298513ddf555551806c775dddc",
            "da894d5df08880c02afb37aaab2c84563315555528e6f88bdddcdc8d03a24888809043208caaab2d89048015555518af",
            "86effddcfa838e44628888c01ad336aaabac838d33235548e88fa6effdddf8800ac422889a1017afffeaab758017ddbd",
            "5545184faf713dddaa8759ddda889a40e6bb316aab750343b355554568ebe08cbddda885152202889a5026c88feaab75",
            "8e160025554508460ee83dddaa871a441a889a48e29337eaabfc000b3323555888fe0eeabdddaa882a44228888d0ba7f",
            "ffeaabfd8ba7ddc9554890baf776bddcab082fddd0889540fed333caabdc8",
        ],
    );
    const V10: (usize, &[&str]) = (
        57,
        &[
            "fe7a17de85eb3f882e1ac306b05208ba5306fac1af2e8bad570a17a112e8ba22877e85e92e882d9b4626b06208feaaaa",
            "aaaaaabf80042872241ac800fb9de83ffa16550bdea179ec5e9d88e7d9cc31eb06330e98d00dac1ac9e89681cc277a16",
            "3407d94319a85e9ca82e31ac366b0629084ab06c2c1ac9e88a1de8317a162004dda178685e9da89ec7ac306b06310a10",
            "b06dac1acfe84efe61a17a1660049311e9e85e9da89bc82dd06b0631019c51e9b21ac9e8fbc5e8403a162185d14179f4",
            "5e9de88f9daa7e4b06fb088a366a2c1ad8e8daf3aa2b7a16ac0b8fc75e285e88a87fbbac7e6b06f904dd50690c1ad368",
            "7b5de85d7a169806424178085e9b2866b5ac7c6b06d90e8db0692c1ad3e87b5570d37a16980b5e8870885e9a2832efb4",
            "7e6b06d988cb4874821ad3607af7e87bfa16980ed1817c0a5e9a688625cc3fcb06db095590090c1ad36892ffcc5b7a16",
            "9c0f118318085e9a28a723ac7e6b06d90f8390690c1ad3680365e83f7a16f80009c17e285e88a8fef7ac2a6b07a90827",
            "706a2c1ac8e8babc61ff7a16f80baa31eba85e80a0bab22d866b07b0082b71ebb41ac560fec3e8561a16b10",
        ],
    );

    fn hex_rows(m: &Matrix) -> String {
        m.iter()
            .map(|row| {
                row.chunks(4)
                    .map(|c| {
                        let v = (0..4)
                            .fold(0, |v, j| v << 1 | c.get(j).copied().unwrap_or(false) as u32);
                        char::from_digit(v, 16).unwrap()
                    })
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn symbols_match_go() {
        let cases = [
            ("http://192.168.1.20:3000/".to_owned(), V2),
            (format!("http://{}/", "a".repeat(150)), V8),
            (format!("http://{}/", "b".repeat(230)), V10),
        ];
        for (text, (size, rows)) in cases {
            let m = encode(&text).expect("fits");
            assert_eq!(m.len(), size, "{text}");
            assert_eq!(hex_rows(&m), rows.concat(), "{text}");
        }
        assert!(encode(&"c".repeat(300)).is_none());
    }

    #[test]
    fn lines_use_half_blocks_and_a_quiet_zone() {
        let m = encode("http://10.0.0.2:3000/").unwrap();
        let l = lines(&m);
        assert_eq!(l.len(), (m.len() + 8).div_ceil(2));
        assert!(l[0].chars().all(|c| c == ' '));
        assert_eq!(l[2].chars().count(), m.len() + 8);
        // The top-left finder's first row is dark.
        assert!(l[2].chars().skip(4).take(7).all(|c| c != ' '));
    }
}
