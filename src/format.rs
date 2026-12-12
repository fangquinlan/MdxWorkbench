pub const KEY_BLOCK_TARGET: usize = 32 * 1024;
pub const RECORD_BLOCK_TARGET: usize = 64 * 1024;
pub const COPY_BUFFER: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct Adler32 {
    inner: adler2::Adler32,
}

impl Adler32 {
    pub fn new() -> Self {
        Self {
            inner: adler2::Adler32::new(),
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.inner.write_slice(bytes);
    }

    pub fn finish(self) -> u32 {
        self.inner.checksum()
    }
}

pub fn adler32(bytes: &[u8]) -> u32 {
    adler2::adler32_slice(bytes)
}

pub fn envelope(payload: &[u8]) -> Vec<u8> {
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(payload, 6);
    let mut output = Vec::with_capacity(8 + compressed.len());
    output.extend_from_slice(&2u32.to_le_bytes());
    output.extend_from_slice(&adler32(payload).to_be_bytes());
    output.extend_from_slice(&compressed);
    output
}

pub fn put_u16_be(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_be_bytes());
}

pub fn put_u64_be(output: &mut Vec<u8>, value: u64) {
    output.extend_from_slice(&value.to_be_bytes());
}

pub fn utf16le(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

pub fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn mdd_header(title: &str) -> Vec<u8> {
    let xml = format!(
        "<Library_Data GeneratedByEngineVersion=\"2.0\" RequiredEngineVersion=\"2.0\" KeyCaseSensitive=\"No\" StripKey=\"No\" Title=\"{}\"/>\0",
        escape_xml(title)
    );
    utf16le(&xml)
}

#[cfg(test)]
mod tests {
    use super::{Adler32, adler32, mdd_header};

    #[test]
    fn adler32_matches_reference_vector_and_incremental_updates() {
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);

        let mut checksum = Adler32::new();
        checksum.update(b"Wiki");
        checksum.update(b"pedia");
        assert_eq!(checksum.finish(), 0x11e6_0398);
    }

    #[test]
    fn mdd_header_has_utf16_nul_terminator() {
        assert!(mdd_header("test").ends_with(&[0, 0]));
    }
}
