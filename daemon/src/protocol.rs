//! The command stream, as mod/src/main/java/weblauncher/render writes it: {u32 op, u32 payload bytes, payload},
//! little-endian and padded to 4 bytes, inside length-prefixed chunks that never split a record.
use std::io::{self, Read};

pub mod op {
    pub const BUF_CREATE: u32 = 1;
    pub const BUF_DATA: u32 = 2;
    pub const BUF_DESTROY: u32 = 4;
    pub const TEX_CREATE: u32 = 5;
    pub const TEX_DATA: u32 = 6;
    pub const TEX_DESTROY: u32 = 7;
    pub const VIEW_CREATE: u32 = 8;
    pub const VIEW_DESTROY: u32 = 9;
    pub const SAMPLER_CREATE: u32 = 10;
    pub const SAMPLER_DESTROY: u32 = 11;
    pub const PIPE_CREATE: u32 = 12;
    pub const PIPE_DESTROY: u32 = 13;
    pub const PASS_BEGIN: u32 = 14;
    pub const PASS_END: u32 = 15;
    pub const SET_PIPE: u32 = 16;
    pub const SET_BUFFER: u32 = 17;
    pub const SET_TEXTURE: u32 = 18;
    pub const PUSH: u32 = 19;
    pub const SCISSOR: u32 = 20;
    pub const SCISSOR_OFF: u32 = 21;
    pub const VERTEX_BUFFER: u32 = 22;
    pub const INDEX_BUFFER: u32 = 23;
    pub const DRAW_INDEXED: u32 = 24;
    pub const DRAW: u32 = 25;
    pub const CLEAR_COLOR: u32 = 26;
    pub const CLEAR_DEPTH: u32 = 27;
    pub const CLEAR_REGION: u32 = 28;
    pub const TEX_COPY: u32 = 29;
    pub const FRAME_STATS: u32 = 31;
    pub const MARK: u32 = 32;
    /// Made here: a BUF_DATA whose moving meshes are encoded (see rigid.rs).
    pub const PACKED: u32 = 40;
    /// Made here, only for tests: a hash of the vertices the PACKED before it must decode to.
    pub const CHECK: u32 = 41;
    /// Made here: {u32 n}. The page answers with n once it has everything before this.
    pub const SYNC: u32 = 42;
    /// Made here: {u32 reason}. Nothing follows.
    pub const END: u32 = 43;
}

/// What the game says a buffer's bytes are for when it sends them.
pub const USAGE_INDEX: u32 = 64;

/// More than any frame or buffer needs; a length beyond it means the two sides lost step.
pub const MAX_CHUNK: usize = 512 << 20;

pub fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("bad command stream: {what}"))
}

/// Reads the next chunk into `chunk`; false at the end of the stream.
pub fn read_chunk(from: &mut impl Read, chunk: &mut Vec<u8>) -> io::Result<bool> {
    let mut length = [0; 4];
    match from.read_exact(&mut length) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        other => other?,
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_CHUNK {
        return Err(bad("oversized chunk"));
    }
    chunk.clear();
    if from.take(length as u64).read_to_end(chunk)? < length {
        return Ok(false); // the game went away in the middle of a chunk
    }
    Ok(true)
}

#[derive(Clone, Copy)]
pub struct Record<'a> {
    pub op: u32,
    /// Where the record starts in its chunk.
    pub at: usize,
    pub payload: &'a [u8],
}

impl<'a> Record<'a> {
    pub fn end(&self) -> usize {
        self.at + 8 + self.payload.len()
    }

    pub fn u32(&self, at: usize) -> io::Result<u32> {
        let bytes = self.payload.get(at..at + 4).ok_or_else(|| bad("short record"))?;
        Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    /// A {u32 bytes, data} field, and where the next field starts.
    pub fn bytes(&self, at: usize) -> io::Result<(&'a [u8], usize)> {
        let length = self.u32(at)? as usize;
        let data = self.payload.get(at + 4..at + 4 + length).ok_or_else(|| bad("short record"))?;
        Ok((data, at + 4 + length.next_multiple_of(4)))
    }

    pub fn text(&self, at: usize) -> io::Result<&'a str> {
        std::str::from_utf8(self.bytes(at)?.0).map_err(|_| bad("text that is not UTF-8"))
    }
}

/// Splits a chunk into its records.
pub fn records<'a>(chunk: &'a [u8], into: &mut Vec<Record<'a>>) -> io::Result<()> {
    let mut at = 0;
    while at < chunk.len() {
        let head = Record { op: 0, at, payload: &chunk[at..] };
        let (op, length) = (head.u32(0)?, head.u32(4)? as usize);
        let payload = chunk.get(at + 8..at + 8 + length).ok_or_else(|| bad("record past its chunk"))?;
        into.push(Record { op, at, payload });
        at += 8 + length;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_records_and_rejects_broken_ones() {
        let chunk: Vec<u8> = [32u32, 8, 3, u32::from_le_bytes(*b"abc\0"), 31, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut found = Vec::new();
        records(&chunk, &mut found).unwrap();
        assert_eq!(found.iter().map(|r| (r.op, r.at, r.end())).collect::<Vec<_>>(), [(32, 0, 16), (31, 16, 24)]);
        assert_eq!(found[0].text(0).unwrap(), "abc");
        assert!(found[1].u32(0).is_err());
        assert!(records(&chunk[..12], &mut Vec::new()).is_err());
        assert!(records(&chunk[..20], &mut Vec::new()).is_err());
    }

    #[test]
    fn a_chunk_cut_short_ends_the_stream() {
        let mut chunk = Vec::new();
        assert!(read_chunk(&mut &[2, 0, 0, 0, 7, 8][..], &mut chunk).unwrap());
        assert_eq!(chunk, [7, 8]);
        assert!(!read_chunk(&mut &[2, 0, 0, 0, 7][..], &mut chunk).unwrap());
        assert!(read_chunk(&mut &[255, 255, 255, 255][..], &mut chunk).is_err());
    }
}
