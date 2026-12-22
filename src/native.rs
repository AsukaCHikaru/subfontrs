//! Safe wrappers around the vendored harfbuzz + woff2 (see `native/shim.cc`).

use std::slice;

extern "C" {
    fn subfont_woff2_to_sfnt(data: *const u8, size: usize, out_size: *mut usize) -> *mut u8;
    fn subfont_subset_to_woff2(
        sfnt: *const u8,
        size: usize,
        codepoints: *const u32,
        num_codepoints: usize,
        out_size: *mut usize,
    ) -> *mut u8;
    fn subfont_free(data: *mut u8);
}

fn take_buffer(call: impl FnOnce(*mut usize) -> *mut u8) -> Option<Vec<u8>> {
    let mut size = 0;
    let data = call(&mut size);
    if data.is_null() {
        return None;
    }
    // SAFETY: on success the shim returns a malloc'ed buffer of `size` bytes that we own.
    let copy = unsafe { slice::from_raw_parts(data, size) }.to_vec();
    unsafe { subfont_free(data) };
    Some(copy)
}

/// Fonts are identified by signature: several `.woff2` files are really raw TrueType.
pub fn to_sfnt(font: Vec<u8>) -> Result<Vec<u8>, String> {
    match font.get(..4) {
        Some(b"wOF2") => {
            take_buffer(|size| unsafe { subfont_woff2_to_sfnt(font.as_ptr(), font.len(), size) })
                .ok_or_else(|| "could not decode WOFF2".to_string())
        }
        Some(b"\0\x01\0\0" | b"true" | b"OTTO") => Ok(font),
        _ => Err("unsupported font format".to_string()),
    }
}

pub fn subset_to_woff2(sfnt: &[u8], codepoints: &[u32]) -> Option<Vec<u8>> {
    take_buffer(|size| unsafe {
        subfont_subset_to_woff2(
            sfnt.as_ptr(),
            sfnt.len(),
            codepoints.as_ptr(),
            codepoints.len(),
            size,
        )
    })
}

fn u16_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?) as u32)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn find_cmap(sfnt: &[u8]) -> Option<&[u8]> {
    let num_tables = u16_at(sfnt, 4)? as usize;
    (0..num_tables)
        .map(|i| 12 + i * 16)
        .find(|&record| sfnt.get(record..record + 4) == Some(b"cmap"))
        .and_then(|record| sfnt.get(u32_at(sfnt, record + 8)? as usize..))
}

fn read_format_4(table: &[u8]) -> Option<Vec<u32>> {
    let seg_x2 = u16_at(table, 6)? as usize;
    let mut found = Vec::new();
    for segment in (0..seg_x2).step_by(2) {
        let end = u16_at(table, 14 + segment)?;
        let start = u16_at(table, 16 + seg_x2 + segment)?;
        let delta = u16_at(table, 16 + 2 * seg_x2 + segment)?;
        let range_at = 16 + 3 * seg_x2 + segment;
        let range_offset = u16_at(table, range_at)? as usize;
        for codepoint in start..=end.min(0xfffe) {
            let glyph = if range_offset == 0 {
                (codepoint + delta) & 0xffff
            } else {
                match u16_at(
                    table,
                    range_at + range_offset + 2 * (codepoint - start) as usize,
                ) {
                    Some(0) | None => 0,
                    Some(glyph) => (glyph + delta) & 0xffff,
                }
            };
            if glyph != 0 {
                found.push(codepoint);
            }
        }
    }
    Some(found)
}

fn read_format_12(table: &[u8]) -> Option<Vec<u32>> {
    let mut found = Vec::new();
    for group in 0..u32_at(table, 12)? as usize {
        let at = 16 + group * 12;
        let (start, end) = (u32_at(table, at)?, u32_at(table, at + 4)?);
        let first_glyph = u32_at(table, at + 8)?;
        // A group starting at glyph 0 maps its first codepoint to .notdef
        found.extend(start + (first_glyph == 0) as u32..=end);
    }
    Some(found)
}

/// Codepoints the font has glyphs for, ascending.
pub fn character_set(sfnt: &[u8]) -> Result<Vec<u32>, String> {
    // Same subtable preference as harfbuzz
    const PREFERENCE: [(u32, u32); 7] = [(3, 10), (0, 6), (0, 4), (3, 1), (0, 3), (0, 2), (0, 1)];

    let read = || {
        let cmap = find_cmap(sfnt)?;
        let records = 0..u16_at(cmap, 2)? as usize;
        let subtable = PREFERENCE.iter().find_map(|&(platform, encoding)| {
            let at = records.clone().map(|i| 4 + i * 8).find(|&at| {
                u16_at(cmap, at) == Some(platform) && u16_at(cmap, at + 2) == Some(encoding)
            })?;
            cmap.get(u32_at(cmap, at + 4)? as usize..)
        })?;
        match u16_at(subtable, 0)? {
            4 => read_format_4(subtable),
            12 => read_format_12(subtable),
            _ => None,
        }
    };
    read().ok_or_else(|| "unsupported cmap table".to_string())
}
