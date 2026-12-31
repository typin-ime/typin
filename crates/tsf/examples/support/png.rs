//! 把畫布存成 PNG，不壓縮；預覽工具用，不必為此多一個相依套件。

use std::path::Path;

use ime_tsf::canvas::Canvas;

pub fn write_png(path: impl AsRef<Path>, canvas: &Canvas) -> std::io::Result<()> {
    let w = canvas.width as u32;
    let h = canvas.height as u32;
    let mut raw = Vec::with_capacity((w * h * 4 + h) as usize);
    for row in canvas.pixels().chunks_exact((w * 4) as usize) {
        raw.push(0);
        for bgra in row.chunks_exact(4) {
            // 畫布是預乘的，PNG 不是。
            let alpha = u32::from(bgra[3]).max(1);
            let plain = |v: u8| ((u32::from(v) * 255 + alpha / 2) / alpha).min(255) as u8;
            raw.extend_from_slice(&[plain(bgra[2]), plain(bgra[1]), plain(bgra[0]), bgra[3]]);
        }
    }
    let mut out = Vec::from(*b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out)
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut chunks = data.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let len = c.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = !0u32;
    for &b in kind.iter().chain(data) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}
