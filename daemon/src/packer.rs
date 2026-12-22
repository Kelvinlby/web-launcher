//! Turns the game's chunks into what the browser gets: shaders as WGSL, moving meshes as matrices. The rest passes through.
use crate::mirror::Mirror;
use crate::protocol::{MAX_CHUNK, Record, USAGE_INDEX, bad, op, records};
use crate::rigid::{self, Encoded, History, STRIDE};
use crate::shaders;
use serde_json::Value;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Ranges = Vec<(i64, i64)>;
/// The pipelines a chunk creates, by where their records start.
pub type Pipelines = HashMap<usize, Arc<Pipeline>>;

/// A pipeline as the browser gets it, and what we need to know about it ourselves.
pub struct Pipeline {
    pub id: u32,
    /// The game's description with WGSL in it.
    pub json: Box<[u8]>,
    /// For each binding, whether it is a texel buffer.
    pub uniforms: Vec<bool>,
    /// Slot, stride, and whether it advances by instance.
    pub vertex_buffers: Vec<(u32, u32, bool)>,
    /// Which bindings place its vertices, as bits, and a hash of the code that does.
    pub vertex_uses: u64,
    pub vertex_hash: u64,
    /// The bits of the vertex index that place its vertices.
    pub index_mask: u32,
    /// It draws one frame of an animated sprite, as the mod says.
    pub sprite: bool,
    /// It replaces every pixel it covers, unless a depth test stops it.
    pub opaque: bool,
    /// It reads vertices in the moving-mesh layout.
    moving: bool,
}

/// Finds, for each buffer, which vertices a chunk's draws read in the moving-mesh layout. Buffers mix layouts; only the
/// draws tell, and guessing instead has corrupted terrain before.
#[derive(Default)]
struct Layouts {
    pipelines: HashMap<u32, Arc<Pipeline>>,
    /// What the game's index buffers hold.
    indices: HashMap<u32, Vec<u8>>,
}

/// The first and last vertex that some indices name; None when they are not all known.
fn span(indices: Option<&Vec<u8>>, size: usize, first: usize, count: usize) -> Option<(i64, i64)> {
    let bytes = indices?.get(first * size..(first + count) * size)?;
    let ends = |(low, high): (u32, u32), v: u32| (low.min(v), high.max(v));
    let none = (u32::MAX, 0);
    let (low, high) = match size {
        2 => bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32).fold(none, ends),
        4 => bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).fold(none, ends),
        _ => return None,
    };
    (low <= high).then_some((low as i64, high as i64))
}

fn is_moving_mesh(pipeline: &Value) -> bool {
    let list = |name: &str| pipeline[name].as_array().map_or(&[][..], |a| a);
    let buffers = list("vertexBuffers");
    buffers.len() == 1
        && buffers[0]["stride"] == STRIDE
        && list("attributes").iter().any(|a| a["slot"] == 0 && a["offset"] == 0 && a["format"] == "RGB32_FLOAT")
}

impl Layouts {
    /// Sorted, merged [from, to) vertex ranges by buffer id.
    fn scan(&mut self, records: &[Record], pipelines: &Pipelines) -> io::Result<HashMap<u32, Ranges>> {
        let mut found: HashMap<u32, Ranges> = HashMap::new();
        let (mut moving, mut buffer, mut offset, mut index_buffer) = (false, 0, 0, (0, 0));
        for r in records {
            match r.op {
                op::PIPE_CREATE => {
                    self.pipelines.insert(r.u32(0)?, pipelines[&r.at].clone());
                }
                op::PIPE_DESTROY => drop(self.pipelines.remove(&r.u32(0)?)),
                op::PASS_BEGIN => (moving, buffer, index_buffer) = (false, 0, (0, 0)),
                op::SET_PIPE => moving = self.pipelines.get(&r.u32(0)?).is_some_and(|p| p.moving),
                op::VERTEX_BUFFER if r.u32(0)? == 0 => (buffer, offset) = (r.u32(4)?, r.u32(8)?),
                op::INDEX_BUFFER => index_buffer = (r.u32(0)?, r.u32(4)? as usize),
                op::BUF_DATA if r.u32(8)? == USAGE_INDEX => {
                    let (at, data) = (r.u32(4)? as usize, &r.payload[12..]);
                    if at + data.len() > MAX_CHUNK {
                        return Err(bad("oversized buffer"));
                    }
                    let held = self.indices.entry(r.u32(0)?).or_default();
                    held.resize(held.len().max(at + data.len()), 0);
                    held[at..at + data.len()].copy_from_slice(data);
                }
                op::BUF_DESTROY => drop(self.indices.remove(&r.u32(0)?)),
                op::DRAW_INDEXED if moving && buffer != 0 && offset as usize % STRIDE == 0 => {
                    let ranges = found.entry(buffer).or_default();
                    for draw in (0..r.payload.len()).step_by(20) {
                        // Only the indices say which vertices a draw reads: sorted meshes bring their own, in any order.
                        let (count, first) = (r.u32(draw)? as usize, r.u32(draw + 8)? as usize);
                        if let Some((low, high)) = span(self.indices.get(&index_buffer.0), index_buffer.1, first, count) {
                            let base = offset as i64 / STRIDE as i64 + r.u32(draw + 12)? as i32 as i64;
                            ranges.push((base + low, base + high + 1));
                        }
                    }
                }
                _ => {}
            }
        }
        for ranges in found.values_mut() {
            ranges.sort_by_key(|r| r.0);
            let mut merged: Ranges = Vec::new();
            for &(from, to) in ranges.iter() {
                match merged.last_mut() {
                    // Joined ranges must keep in step, four vertices to a quad.
                    Some(last) if from <= last.1 && (from - last.0) % 4 == 0 => last.1 = last.1.max(to),
                    Some(last) if from < last.1 => {}
                    _ => merged.push((from, to)),
                }
            }
            *ranges = merged;
        }
        Ok(found)
    }
}

/// The parts of ranges inside a write of count vertices at first, counted from its start.
fn within(ranges: &[(i64, i64)], first: i64, count: i64) -> Vec<(usize, usize)> {
    let part = |&(a, b): &(i64, i64)| {
        let from = if a < first { first + (a - first).rem_euclid(4) } else { a };
        let to = b.min(first + count);
        (to - from >= 8).then(|| ((from - first) as usize, (to - first) as usize))
    };
    ranges.iter().filter_map(part).collect()
}

/// Translates the shaders of every pipeline the records create, on a few threads: at startup there are over a hundred.
pub fn pipelines(records: &[Record]) -> io::Result<Pipelines> {
    let created: Vec<&Record> = records.iter().filter(|r| r.op == op::PIPE_CREATE).collect();
    if created.is_empty() {
        return Ok(HashMap::new());
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
    std::thread::scope(|scope| {
        let work: Vec<_> = created
            .chunks(created.len().div_ceil(threads))
            .map(|part| scope.spawn(move || part.iter().map(|r| Ok((r.at, Arc::new(pipeline(r)?)))).collect::<io::Result<Vec<_>>>()))
            .collect();
        let mut all = HashMap::new();
        for part in work {
            all.extend(part.join().expect("a panic in a shader is caught")?);
        }
        Ok(all)
    })
}

fn pipeline(record: &Record) -> io::Result<Pipeline> {
    let (json, mut at) = record.bytes(4)?;
    let mut info: Value = serde_json::from_slice(json)?;
    let count = record.u32(at)? as usize;
    at += 4;
    let (mut vertex_uses, mut vertex_hash, mut discards) = (u64::MAX, 0, true);
    for stage in 0..count {
        let (spirv, next) = record.bytes(at)?;
        at = next;
        match shaders::translate(spirv) {
            Ok(shader) => {
                if info["stages"][stage]["type"] == "VERTEX" {
                    let mut hasher = DefaultHasher::new();
                    spirv.hash(&mut hasher);
                    (vertex_uses, vertex_hash) = (shader.uses, hasher.finish());
                } else {
                    discards = shader.discards;
                }
                info["stages"][stage]["wgsl"] = shader.wgsl.into();
            }
            Err(why) => info["error"] = why.into(),
        }
    }
    let list = |name: &str| info[name].as_array().map_or(&[][..], |a| a);
    let number = |v: &Value| v.as_u64().unwrap_or(0) as u32;
    let depth = &info["depth"];
    Ok(Pipeline {
        id: record.u32(0)?,
        json: info.to_string().into_bytes().into(),
        uniforms: list("uniforms").iter().map(|u| u["type"] == "TEXEL_BUFFER").collect(),
        vertex_buffers: list("vertexBuffers").iter().map(|b| (number(&b["slot"]), number(&b["stride"]), number(&b["stepRate"]) > 0)).collect(),
        vertex_uses,
        vertex_hash,
        index_mask: info["indexMask"].as_u64().map_or(u32::MAX, |m| m as u32),
        sprite: !info["indexMask"].is_null(),
        opaque: !discards && (depth.is_null() || depth["compare"] == "ALWAYS_PASS") && list("targets").iter().all(|t| t["blend"].is_null() && t["mask"].as_i64().unwrap_or(0) & 15 == 15),
        moving: is_moving_mesh(&info),
    })
}

fn put(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
}

/// Follows the game's stream, whether or not a browser is there to get it.
#[derive(Default)]
pub struct Reader {
    layouts: Layouts,
}

/// What a chunk needs worked out once, for whoever gets it.
pub struct Prepared {
    pub pipelines: Pipelines,
    moving: HashMap<u32, Ranges>,
}

impl Reader {
    pub fn read(&mut self, records: &[Record]) -> io::Result<Prepared> {
        let pipelines = pipelines(records)?;
        let moving = self.layouts.scan(records, &pipelines)?;
        Ok(Prepared { pipelines, moving })
    }
}

/// Encodes for one browser.
pub struct Packer {
    history: History,
    encoded: Encoded,
    words: Vec<u32>,
    /// Adds a CHECK record after every PACKED one.
    check: bool,
    /// Time spent in the moving-mesh codec alone.
    pub encoding: Duration,
}

impl Packer {
    pub fn new(check: bool) -> Self {
        Self { history: History::new(), encoded: Encoded::default(), words: Vec::new(), check, encoding: Duration::ZERO }
    }

    /// Appends the outgoing form of a chunk, length first.
    pub fn pack(&mut self, chunk: &[u8], records: &[Record], prepared: &Prepared, out: &mut Vec<u8>) -> io::Result<()> {
        let start = out.len();
        put(out, &[0]);
        let Prepared { pipelines, moving } = prepared;
        let mut copied = 0;
        for r in records {
            match r.op {
                op::FRAME_STATS => self.history.end_frame(),
                op::PIPE_CREATE => {
                    out.extend_from_slice(&chunk[copied..r.at]);
                    let json = &pipelines[&r.at].json;
                    let padded = json.len().next_multiple_of(4);
                    put(out, &[op::PIPE_CREATE, 8 + padded as u32, r.u32(0)?, json.len() as u32]);
                    out.extend_from_slice(json);
                    out.resize(out.len() + padded - json.len(), 0);
                    copied = r.end();
                }
                op::BUF_DATA => {
                    let (Some(ranges), offset) = (moving.get(&r.u32(0)?), r.u32(4)? as usize) else { continue };
                    if offset % STRIDE != 0 {
                        continue;
                    }
                    let data = &r.payload[12..];
                    let (vertices, tail) = data.split_at(data.len() / STRIDE * STRIDE);
                    let ranges = within(ranges, (offset / STRIDE) as i64, (vertices.len() / STRIDE) as i64);
                    if ranges.is_empty() {
                        continue;
                    }
                    let start = Instant::now();
                    self.words.clear();
                    self.words.extend(vertices.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())));
                    let fits = rigid::encode(&mut self.history, &self.words, &ranges, &mut self.encoded);
                    self.encoding += start.elapsed();
                    if !fits {
                        continue;
                    }
                    out.extend_from_slice(&chunk[copied..r.at]);
                    copied = r.end();
                    self.write_packed(r, tail, out)?;
                    if self.check {
                        put(out, &[op::CHECK, 4, self.history.check(vertices.len() / STRIDE)]);
                    }
                }
                _ => {}
            }
        }
        out.extend_from_slice(&chunk[copied..]);
        let length = (out.len() - start - 4) as u32;
        out[start..start + 4].copy_from_slice(&length.to_le_bytes());
        Ok(())
    }

    fn write_packed(&self, write: &Record, tail: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        let Encoded { control, matrices, tints, raw } = &self.encoded;
        let size = 24 + control.len() * 4 + matrices.len() * 2 + tints.len() * 4 + raw.len() * 4 + tail.len();
        put(out, &[op::PACKED, size as u32, write.u32(0)?, write.u32(4)?, control.len() as u32, tints.len() as u32, raw.len() as u32 * 4, tail.len() as u32]);
        control.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
        matrices.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
        put(out, tints);
        put(out, raw);
        out.extend_from_slice(tail);
        Ok(())
    }
}

/// One endless zstd stream over packed chunks. Its long window finds the last frames again, which is the delta coding.
pub struct Compressor(zstd::stream::write::Encoder<'static, Vec<u8>>);

impl Compressor {
    pub fn new() -> io::Result<Self> {
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3)?;
        encoder.window_log(23)?; // the most browsers accept
        Ok(Self(encoder))
    }

    /// Compresses a piece and returns everything the browser needs to have all of it.
    pub fn add(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        use std::io::Write;
        self.0.write_all(data)?;
        self.0.flush()?;
        Ok(std::mem::take(self.0.get_mut()))
    }

    pub fn finish(self) -> io::Result<Vec<u8>> {
        self.0.finish()
    }
}

/// All steps for one chunk after another.
pub struct Pipe {
    reader: Reader,
    pub packer: Packer,
    compressor: Compressor,
    packed: Vec<u8>,
}

/// What became of one chunk.
pub struct Sent {
    pub data: Vec<u8>,
    pub packing: Duration,
    pub compressing: Duration,
}

impl Pipe {
    pub fn new(check: bool) -> io::Result<Self> {
        Ok(Self { reader: Reader::default(), packer: Packer::new(check), compressor: Compressor::new()?, packed: Vec::new() })
    }

    /// `follow` is false while the page that this is for has not joined yet.
    pub fn send(&mut self, chunk: &[u8], mirror: &Mutex<Mirror>, follow: bool) -> io::Result<Sent> {
        let start = Instant::now();
        let mut list = Vec::new();
        records(chunk, &mut list)?;
        self.packed.clear();
        let prepared = self.reader.read(&list)?;
        mirror.lock().unwrap().apply(&list, &prepared.pipelines)?;
        if !follow {
            return Ok(Sent { data: Vec::new(), packing: start.elapsed(), compressing: Duration::ZERO });
        }
        self.packer.pack(chunk, &list, &prepared, &mut self.packed)?;
        let packed = Instant::now();
        let data = self.compressor.add(&self.packed)?;
        Ok(Sent { data, packing: packed - start, compressing: packed.elapsed() })
    }

    /// Compresses a chunk that was made here.
    pub fn compress(&mut self, piece: &[u8]) -> io::Result<Vec<u8>> {
        let mut chunk = (piece.len() as u32).to_le_bytes().to_vec();
        chunk.extend_from_slice(piece);
        self.compressor.add(&chunk)
    }

    pub fn finish(self) -> io::Result<Vec<u8>> {
        self.compressor.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Layouts, Pipeline, records, within};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn record(op: u32, values: &[u32]) -> Vec<u8> {
        [op, values.len() as u32 * 4].iter().chain(values).flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Each sorted draw has its own part of one index buffer, whose indices count from the draw's base vertex.
    #[test]
    fn sorted_draws_cover_the_vertices_their_indices_name() {
        let indices = [4, 5, 6, 6, 7, 4, 0, 1, 2, 2, 3, 0];
        let chunk = [
            record(14, &[]),
            record(16, &[1]),
            record(2, &[&[9, 0, 64], &indices[..], &indices[..]].concat()),
            record(22, &[0, 5, 0, 3600]),
            record(23, &[9, 4]),
            record(24, &[12, 1, 0, 0, 0, 12, 1, 12, 40, 0]),
            record(24, &[12, 1, 13, 60, 0]), // reads past what is known of the index buffer
        ]
        .concat();
        let mut list = Vec::new();
        records(&chunk, &mut list).unwrap();
        let mut layouts = Layouts::default();
        let pipeline = Pipeline { id: 1, json: Box::default(), uniforms: vec![], vertex_buffers: vec![], vertex_uses: 0, vertex_hash: 0, index_mask: 0, sprite: false, opaque: false, moving: true };
        layouts.pipelines.insert(1, Arc::new(pipeline));
        assert_eq!(layouts.scan(&list, &HashMap::new()).unwrap()[&5], [(0, 8), (40, 48)]);
    }

    #[test]
    fn ranges_inside_a_write_keep_whole_quads() {
        assert_eq!(within(&[(0, 100)], 0, 100), [(0, 100)]);
        assert_eq!(within(&[(0, 100)], 10, 100), [(2, 90)]);
        assert_eq!(within(&[(20, 40)], 10, 16), []);
        assert_eq!(within(&[(20, 40)], 10, 20), [(10, 20)]);
        assert_eq!(within(&[(-2, 40)], 0, 40), [(2, 40)]);
    }
}
