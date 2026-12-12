//! Workbench v1 trailer: one zlib stream after the MDX record section.
//! In source order, store the difference from the preceding physical ordinal
//! (initially zero) as a wrapping little-endian u64. Sorted runs compress well.

use crate::AppResult;
use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use mdictlib::{Limits, MdxFile};
use std::io::{BufWriter, Write};

pub const ATTRIBUTE: &str = "MdxWorkbenchOrder";

fn table_bytes(count: usize) -> AppResult<usize> {
    count
        .checked_mul(8)
        .filter(|&bytes| bytes <= Limits::large_dictionary().locator_bytes())
        .ok_or_else(|| "词条顺序表超过索引内存上限".into())
}

pub fn write(
    output: &mut impl Write,
    source_ordinals: impl ExactSizeIterator<Item = usize>,
) -> AppResult<()> {
    table_bytes(source_ordinals.len())?;
    let mut physical = vec![0u64; source_ordinals.len()];
    for (index, source) in source_ordinals.enumerate() {
        physical[source] = index as u64;
    }
    let mut encoder = ZlibEncoder::new(output, Compression::fast());
    let mut writer = BufWriter::with_capacity(64 * 1024, &mut encoder);
    let mut previous = 0;
    for index in physical {
        writer.write_all(&index.wrapping_sub(previous).to_le_bytes())?;
        previous = index;
    }
    writer.flush()?;
    drop(writer);
    encoder.finish()?;
    Ok(())
}

/// Return the source position of each physical row, including duplicate keys.
pub fn read(file: &MdxFile) -> AppResult<Option<Vec<usize>>> {
    match file.header().attribute(ATTRIBUTE) {
        None => return Ok(None),
        Some("1") => (),
        Some(version) => return Err(format!("不支持的词条顺序表版本：{version}").into()),
    }
    let count = usize::try_from(file.len())?;
    let bytes = table_bytes(count)?;
    // Allow zlib overhead for incompressible input, but never read an
    // arbitrarily large file suffix on the strength of a header attribute.
    let limit = bytes + bytes / 16 + 64;
    let compressed = file.trailing_data(limit)?;
    decode(&compressed, count, bytes).map(Some)
}

fn decode(compressed: &[u8], count: usize, bytes: usize) -> AppResult<Vec<usize>> {
    let mut raw = Vec::new();
    raw.try_reserve_exact(bytes + 1)?;
    let mut decoder = Decompress::new(true);
    let status = decoder
        .decompress_vec(compressed, &mut raw, FlushDecompress::Finish)
        .map_err(|_| "词条顺序表解压或校验失败")?;
    if status != Status::StreamEnd
        || decoder.total_in() != compressed.len() as u64
        || raw.len() != bytes
    {
        return Err("词条顺序表长度不符或数据不完整".into());
    }
    let mut positions = vec![usize::MAX; count];
    let mut physical = 0u64;
    for (source, delta) in raw.chunks_exact(8).enumerate() {
        physical = physical.wrapping_add(u64::from_le_bytes(delta.try_into()?));
        let slot = positions
            .get_mut(usize::try_from(physical)?)
            .ok_or("词条顺序表序号越界")?;
        if *slot != usize::MAX {
            return Err("词条顺序表序号重复".into());
        }
        *slot = source;
    }
    Ok(positions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_complete_permutation_and_exactly_one_stream() {
        let mut bytes = Vec::new();
        write(&mut bytes, [2, 0, 1].into_iter()).unwrap();
        assert_eq!(decode(&bytes, 3, 24).unwrap(), [2, 0, 1]);
        assert!(decode(&bytes[..bytes.len() - 1], 3, 24).is_err());
        assert!(decode(&bytes, 2, 16).is_err());
        bytes.push(0);
        assert!(decode(&bytes, 3, 24).is_err());
        for second_delta in [0u64, 2] {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&0u64.to_le_bytes()).unwrap();
            encoder.write_all(&second_delta.to_le_bytes()).unwrap();
            assert!(decode(&encoder.finish().unwrap(), 2, 16).is_err());
        }
        assert!(table_bytes(usize::MAX).is_err());
    }
}
