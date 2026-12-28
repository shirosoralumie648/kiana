//! 终端里画二维码：字节模式、纠错等级 L、版本 1-10、固定掩码 0。
//!
//! 只做 `/phone` 链接够用的范围（最多约 270 字节），不选最优掩码也不求最短。

const ECC_PER_BLOCK: [usize; 11] = [0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18];
const BLOCKS: [usize; 11] = [0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4];
const TOTAL_CODEWORDS: [usize; 11] = [0, 26, 44, 70, 100, 134, 172, 196, 242, 292, 346];
const ALIGN: [&[usize]; 11] = [
    &[],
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

fn data_codewords(version: usize) -> usize {
    TOTAL_CODEWORDS[version] - ECC_PER_BLOCK[version] * BLOCKS[version]
}

fn push_bits(out: &mut Vec<bool>, value: u32, len: usize) {
    for i in (0..len).rev() {
        out.push((value >> i) & 1 != 0);
    }
}

fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u16 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= ((y as u16 >> i) & 1) * x as u16;
    }
    z as u8
}

fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = gf_mul(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    result
}

fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ result[0];
        result.remove(0);
        result.push(0);
        for i in 0..result.len() {
            result[i] ^= gf_mul(divisor[i], factor);
        }
    }
    result
}

fn interleave(version: usize, data: &[u8]) -> Vec<u8> {
    let blocks = BLOCKS[version];
    let ecc = ECC_PER_BLOCK[version];
    let raw = TOTAL_CODEWORDS[version];
    let num_short = blocks - raw % blocks;
    let short_len = raw / blocks;

    let mut out_blocks: Vec<Vec<u8>> = Vec::with_capacity(blocks);
    let divisor = rs_divisor(ecc);
    let mut k = 0usize;
    for i in 0..blocks {
        let dat_len = short_len - ecc + usize::from(i >= num_short);
        let mut dat = data[k..k + dat_len].to_vec();
        k += dat_len;
        let ecc_bytes = rs_remainder(&dat, &divisor);
        if i < num_short {
            dat.push(0);
        }
        dat.extend_from_slice(&ecc_bytes);
        out_blocks.push(dat);
    }

    let mut result = Vec::with_capacity(raw);
    for i in 0..out_blocks[0].len() {
        for (j, block) in out_blocks.iter().enumerate() {
            if i != short_len - ecc || j >= num_short {
                result.push(block[i]);
            }
        }
    }
    result
}

fn set_function(
    modules: &mut [Vec<bool>],
    is_function: &mut [Vec<bool>],
    x: usize,
    y: usize,
    dark: bool,
) {
    modules[y][x] = dark;
    is_function[y][x] = true;
}

fn draw_finder(modules: &mut [Vec<bool>], is_function: &mut [Vec<bool>], cx: i32, cy: i32) {
    let size = modules.len() as i32;
    for dy in -4..=4 {
        for dx in -4..=4 {
            let x = cx + dx;
            let y = cy + dy;
            if (0..size).contains(&x) && (0..size).contains(&y) {
                let dist = dx.abs().max(dy.abs());
                set_function(
                    modules,
                    is_function,
                    x as usize,
                    y as usize,
                    dist != 2 && dist != 4,
                );
            }
        }
    }
}

fn draw_alignment(modules: &mut [Vec<bool>], is_function: &mut [Vec<bool>], cx: i32, cy: i32) {
    for dy in -2..=2 {
        for dx in -2..=2 {
            let x = (cx + dx) as usize;
            let y = (cy + dy) as usize;
            set_function(modules, is_function, x, y, dx.abs().max(dy.abs()) != 1);
        }
    }
}

fn draw_format_bits(
    modules: &mut [Vec<bool>],
    is_function: &mut [Vec<bool>],
    size: usize,
    mask: u32,
) {
    let data: u32 = (1 << 3) | mask; // 纠错等级 L 的 formatbits 是 1
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    let bits = ((data << 10) | rem) ^ 0x5412;
    let bit = |i: u32| (bits >> i) & 1 != 0;

    for i in 0..6 {
        set_function(modules, is_function, 8, i, bit(i as u32));
    }
    set_function(modules, is_function, 8, 7, bit(6));
    set_function(modules, is_function, 8, 8, bit(7));
    set_function(modules, is_function, 7, 8, bit(8));
    for i in 9..15 {
        set_function(modules, is_function, (14 - i) as usize, 8, bit(i));
    }

    for i in 0..8 {
        set_function(modules, is_function, size - 1 - i, 8, bit(i as u32));
    }
    for i in 8..15 {
        set_function(modules, is_function, 8, size - 15 + i, bit(i as u32));
    }
    set_function(modules, is_function, 8, size - 8, true);
}

fn draw_version(
    modules: &mut [Vec<bool>],
    is_function: &mut [Vec<bool>],
    size: usize,
    version: usize,
) {
    if version < 7 {
        return;
    }
    let mut rem = version as u32;
    for _ in 0..12 {
        rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
    }
    let bits = ((version as u32) << 12) | rem;
    for i in 0..18usize {
        let dark = (bits >> i) & 1 != 0;
        let a = size - 11 + i % 3;
        let b = i / 3;
        set_function(modules, is_function, a, b, dark);
        set_function(modules, is_function, b, a, dark);
    }
}

fn encode(text: &str) -> Option<Vec<Vec<bool>>> {
    let data = text.as_bytes();
    let mut version = 0usize;
    for v in 1..=10 {
        let count_bits = if v <= 9 { 8 } else { 16 };
        if 4 + count_bits + data.len() * 8 <= data_codewords(v) * 8 {
            version = v;
            break;
        }
    }
    if version == 0 {
        return None;
    }

    let mut bits = Vec::new();
    push_bits(&mut bits, 0b0100, 4);
    push_bits(
        &mut bits,
        data.len() as u32,
        if version <= 9 { 8 } else { 16 },
    );
    for &byte in data {
        push_bits(&mut bits, byte as u32, 8);
    }
    let capacity = data_codewords(version) * 8;
    let terminator = 4.min(capacity - bits.len());
    for _ in 0..terminator {
        bits.push(false);
    }
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut codewords: Vec<u8> = bits
        .chunks(8)
        .map(|chunk| chunk.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b)))
        .collect();
    let mut pad = 0xECu8;
    while codewords.len() < data_codewords(version) {
        codewords.push(pad);
        pad ^= 0xEC ^ 0x11;
    }

    let all = interleave(version, &codewords);

    let size = 17 + 4 * version;
    let mut modules = vec![vec![false; size]; size];
    let mut is_function = vec![vec![false; size]; size];

    for i in 0..size {
        set_function(&mut modules, &mut is_function, 6, i, i % 2 == 0);
        set_function(&mut modules, &mut is_function, i, 6, i % 2 == 0);
    }
    draw_finder(&mut modules, &mut is_function, 3, 3);
    draw_finder(&mut modules, &mut is_function, size as i32 - 4, 3);
    draw_finder(&mut modules, &mut is_function, 3, size as i32 - 4);

    let centers = ALIGN[version];
    let n = centers.len();
    for i in 0..n {
        for j in 0..n {
            if (i == 0 && j == 0) || (i == 0 && j == n - 1) || (i == n - 1 && j == 0) {
                continue;
            }
            draw_alignment(
                &mut modules,
                &mut is_function,
                centers[i] as i32,
                centers[j] as i32,
            );
        }
    }

    draw_format_bits(&mut modules, &mut is_function, size, 0);
    draw_version(&mut modules, &mut is_function, size, version);

    let mut i = 0usize;
    let mut right = size as i32 - 1;
    while right >= 1 {
        let r = if right <= 6 { right - 1 } else { right };
        for vert in 0..size {
            for j in 0..2 {
                let x = (r - j) as usize;
                let upward = ((r + 1) & 2) == 0;
                let y = if upward { size - 1 - vert } else { vert };
                if !is_function[y][x] && i < all.len() * 8 {
                    modules[y][x] = (all[i >> 3] >> (7 - (i & 7))) & 1 != 0;
                    i += 1;
                }
            }
        }
        right -= 2;
    }

    for y in 0..size {
        for x in 0..size {
            if !is_function[y][x] && (x + y) % 2 == 0 {
                modules[y][x] = !modules[y][x];
            }
        }
    }
    draw_format_bits(&mut modules, &mut is_function, size, 0);

    Some(modules)
}

/// 把二维码画成半高方块文本（一个字符宽一个模块、一行两个模块），带 4 模块静区。
/// 文本太长（超出 10 版）时返回 None。
pub fn render(text: &str) -> Option<Vec<String>> {
    let modules = encode(text)?;
    let size = modules.len();
    let quiet = 4usize;
    let full = size + quiet * 2;
    let mut grid = vec![vec![false; full]; full];
    for (y, row) in modules.iter().enumerate() {
        for (x, &dark) in row.iter().enumerate() {
            grid[y + quiet][x + quiet] = dark;
        }
    }
    if full % 2 == 1 {
        grid.push(vec![false; full]);
    }
    let mut lines = Vec::with_capacity(grid.len() / 2);
    for pair in grid.chunks(2) {
        let mut line = String::with_capacity(full);
        for x in 0..full {
            let top = pair[0][x];
            let bottom = pair[1][x];
            line.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        lines.push(line);
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_text_is_version_one() {
        let modules = encode("HELLO").unwrap();
        assert_eq!(modules.len(), 21);
        // 左上角定位图案：外框实、第二圈空、中心 3x3 实
        assert!(modules[0][0]);
        assert!(!modules[1][1]);
        assert!(modules[3][3]);
        assert!(!modules[4][4]);
    }

    #[test]
    fn long_text_grows_version() {
        let short = encode(&"a".repeat(10)).unwrap().len();
        let long = encode(&"a".repeat(60)).unwrap().len();
        assert!(long > short);
    }

    #[test]
    fn too_long_is_none() {
        assert!(encode(&"a".repeat(400)).is_none());
        assert!(render(&"a".repeat(400)).is_none());
    }

    #[test]
    fn render_lines_are_rectangular() {
        let lines = render("https://kiana.example/phone#t=abc").unwrap();
        assert!(!lines.is_empty());
        let width = lines[0].chars().count();
        assert!(lines.iter().all(|line| line.chars().count() == width));
    }
}
