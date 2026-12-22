//! What a browser that joins later has to be given: everything the game has made so far, as a browser that was there from
//! the start would have it.
//!
//! Buffers, uploads and descriptions are kept as they are. The hard part is textures that only the browser's GPU ever
//! holds: the game draws its atlases with render passes, once, from resources it then destroys. For those the draws
//! themselves are kept, with a copy of everything they read. That journal would grow forever, so `compact` walks it
//! backwards and drops whatever later operations wrote over and nothing kept has read.
use crate::packer::Pipeline;
use crate::protocol::{MAX_CHUNK, Record, bad, op};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::{Arc, Mutex};

/// Buffers are resent in blocks of this size.
const BLOCK: usize = 16 << 10;
/// About how much one outgoing piece holds.
const PIECE: usize = 2 << 20;
/// Our own ids, for what exists only while a page catches up. The game counts up from 1.
const TEMPORARY: u32 = 1 << 31;
/// A texture that is cleared before any other use in this many frames in a row is a canvas: the next frame makes it anew.
const CANVAS_AFTER: u32 = 3;
/// Where a page stops looking for one rectangle inside another; equal ones are always found.
const MOST_RECTS: usize = 64;

mod usage {
    pub const VERTEX: u32 = 32;
    pub const TEXEL: u32 = 256;
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Rect {
    fn new([x, y, w, h]: [u32; 4]) -> Self {
        Self { x, y, w, h }
    }

    fn holds(&self, o: &Rect) -> bool {
        self.x <= o.x && self.y <= o.y && self.x as u64 + self.w as u64 >= o.x as u64 + o.w as u64 && self.y as u64 + self.h as u64 >= o.y as u64 + o.h as u64
    }

    fn meet(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let end = |a: u32, b: u32, c: u32, d: u32| a.saturating_add(b).min(c.saturating_add(d));
        Rect { x, y, w: end(self.x, self.w, o.x, o.w).saturating_sub(x), h: end(self.y, self.h, o.y, o.h).saturating_sub(y) }
    }
}

struct Buffer {
    data: Vec<u8>,
    usage: u32,
    /// When each block last changed; 0 is never.
    stamps: Vec<u64>,
}

/// One texture as it was created. Operations hold on to it after the game has destroyed it.
struct Texture {
    id: u32,
    width: u32,
    height: u32,
    layers: u32,
    mips: u32,
    create: Box<[u8]>,
}

struct LiveTexture {
    texture: Arc<Texture>,
    /// Whether this frame began with clearing it; None while the frame has not used it.
    cleared: Option<bool>,
    /// Frames in a row that did.
    streak: u32,
}

impl LiveTexture {
    fn canvas(&self) -> bool {
        self.streak >= CANVAS_AFTER
    }
}

#[derive(Clone, PartialEq, Eq)]
struct View {
    texture: Arc<Texture>,
    mip: u32,
    mips: u32,
}

impl PartialEq for Texture {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for Texture {}

/// One mip level of one layer.
type Part = (u32, u32, u32);

struct Write {
    part: Part,
    /// None is all of it.
    rect: Option<Rect>,
}

struct Operation {
    order: u64,
    kind: Kind,
    textures: Vec<Arc<Texture>>,
    writes: Vec<Write>,
    /// Texture, first mip and mip count.
    reads: Vec<(Arc<Texture>, u32, u32)>,
    cover: Cover,
}

/// What an operation leaves of what was there before.
enum Cover {
    /// Nothing, in the rectangles it writes.
    Rect,
    /// Nothing where it draws, and every draw with this key draws in the same place.
    Same(u128),
    /// Perhaps something.
    Partly,
}

enum Kind {
    /// The game's own record.
    Plain(u32, Box<[u8]>),
    /// Clears one attachment of a pass: view, is it depth, value.
    Attachment(View, bool, [u32; 4]),
    Draw(Box<Draw>),
}

struct Draw {
    pass: Arc<Pass>,
    scissor: Rect,
    pipeline: Arc<Pipeline>,
    bindings: Arc<[Binding]>,
    push: Arc<[u8]>,
    /// Slot and bytes.
    vertices: Vec<(u32, Arc<[u8]>)>,
    indices: Option<(Arc<[u8]>, u32)>,
    parameters: [u32; 5],
}

struct Pass {
    colors: Vec<Option<View>>,
    depth: Option<View>,
}

#[derive(Clone)]
enum Binding {
    None,
    Buffer { bytes: Arc<[u8]>, texel: bool },
    Texture { view: View, sampler: u32 },
}

/// The pass being read.
struct Reading {
    pass: Arc<Pass>,
    area: Rect,
    scissor: Rect,
    pipeline: Option<Arc<Pipeline>>,
    bindings: Vec<Option<[u32; 4]>>,
    vertices: [Option<[u32; 3]>; 16],
    push: Box<[u8]>,
    indices: Option<(u32, u32)>,
    /// Whether anything it draws into must be kept.
    keep: bool,
}

#[derive(Default)]
pub struct Mirror {
    clock: u64,
    buffers: HashMap<u32, Buffer>,
    textures: HashMap<u32, LiveTexture>,
    views: HashMap<u32, View>,
    /// Samplers are few and small, so those the game destroyed stay: a kept draw may need them.
    samplers: HashMap<u32, (Box<[u8]>, bool)>,
    pipelines: HashMap<u32, Arc<Pipeline>>,
    journal: Vec<Arc<Operation>>,
    /// The journal's length at which to look for what can go.
    compact_at: usize,
    /// Equal bytes are kept once.
    interned: HashSet<Arc<[u8]>>,
    used: Vec<u32>,
    reading: Option<Reading>,
}

#[derive(Default)]
pub struct Size {
    pub buffers: usize,
    pub journal: usize,
    pub operations: usize,
}

fn slice(buffers: &HashMap<u32, Buffer>, id: u32, from: usize, to: usize) -> Option<&[u8]> {
    buffers.get(&id)?.data.get(from..to)
}

impl Mirror {
    /// Follows a chunk of the game's stream. `pipelines` has what its PIPE_CREATE records made.
    pub fn apply(&mut self, records: &[Record], pipelines: &HashMap<usize, Arc<Pipeline>>) -> io::Result<()> {
        for r in records {
            self.clock += 1;
            match r.op {
                op::BUF_CREATE => {
                    let size = r.u32(4)? as usize;
                    if size > MAX_CHUNK {
                        return Err(bad("oversized buffer"));
                    }
                    // Zeroed memory is only taken from the system once something is written to it.
                    self.buffers.insert(r.u32(0)?, Buffer { data: vec![0; size], usage: 0, stamps: vec![0; size.div_ceil(BLOCK)] });
                }
                op::BUF_DATA => {
                    let (at, data) = (r.u32(4)? as usize, r.payload.get(12..).unwrap_or(&[]));
                    let buffer = self.buffers.get_mut(&r.u32(0)?).ok_or_else(|| bad("data for no buffer"))?;
                    buffer.usage |= r.u32(8)?;
                    buffer.data.get_mut(at..at + data.len()).ok_or_else(|| bad("data past its buffer"))?.copy_from_slice(data);
                    if !data.is_empty() {
                        buffer.stamps[at / BLOCK..=(at + data.len() - 1) / BLOCK].fill(self.clock);
                    }
                }
                op::BUF_DESTROY => drop(self.buffers.remove(&r.u32(0)?)),
                op::TEX_CREATE => {
                    let [id, width, height, layers, mips] = [r.u32(0)?, r.u32(8)?, r.u32(12)?, r.u32(16)?, r.u32(20)?];
                    if layers > 4096 || mips > 32 {
                        return Err(bad("impossible texture"));
                    }
                    let texture = Arc::new(Texture { id, width, height, layers, mips, create: r.payload.into() });
                    self.textures.insert(id, LiveTexture { texture, cleared: None, streak: 0 });
                }
                op::TEX_DESTROY => drop(self.textures.remove(&r.u32(0)?)),
                op::VIEW_CREATE => {
                    let view = View { texture: self.texture(r.u32(4)?)?, mip: r.u32(8)?, mips: r.u32(12)? };
                    self.views.insert(r.u32(0)?, view);
                }
                op::VIEW_DESTROY => drop(self.views.remove(&r.u32(0)?)),
                op::SAMPLER_CREATE => drop(self.samplers.insert(r.u32(0)?, (r.payload.into(), true))),
                op::SAMPLER_DESTROY => {
                    if let Some(sampler) = self.samplers.get_mut(&r.u32(0)?) {
                        sampler.1 = false;
                    }
                }
                op::PIPE_CREATE => drop(self.pipelines.insert(r.u32(0)?, pipelines[&r.at].clone())),
                op::PIPE_DESTROY => drop(self.pipelines.remove(&r.u32(0)?)),
                op::TEX_DATA => {
                    let texture = self.texture(r.u32(0)?)?;
                    let rect = Rect::new([r.u32(12)?, r.u32(16)?, r.u32(20)?, r.u32(24)?]);
                    self.touch(texture.id, false);
                    self.plain(r, vec![self.write(&texture, r.u32(4)?, r.u32(8)?, rect)], vec![texture], vec![]);
                }
                op::CLEAR_COLOR | op::CLEAR_DEPTH => {
                    let texture = self.texture(r.u32(0)?)?;
                    self.touch(texture.id, true);
                    let parts = (0..texture.mips).flat_map(|mip| (0..texture.layers).map(move |layer| (mip, layer)));
                    let writes = parts.map(|(mip, layer)| Write { part: (texture.id, mip, layer), rect: None }).collect();
                    self.plain(r, writes, vec![texture], vec![]);
                }
                op::CLEAR_REGION => {
                    let both = vec![self.texture(r.u32(0)?)?, self.texture(r.u32(4)?)?];
                    let rect = Rect::new([r.u32(8)?, r.u32(12)?, r.u32(16)?, r.u32(20)?]);
                    let mip = r.u32(24)?;
                    let writes = both.iter().map(|t| self.write(t, mip, 0, rect)).collect();
                    both.iter().for_each(|t| self.touch(t.id, false));
                    self.plain(r, writes, both, vec![]);
                }
                op::TEX_COPY => {
                    let (from, to, mip) = (self.texture(r.u32(0)?)?, self.texture(r.u32(4)?)?, r.u32(8)?);
                    let rect = Rect::new([r.u32(12)?, r.u32(16)?, r.u32(28)?, r.u32(32)?]);
                    self.touch(from.id, false);
                    self.touch(to.id, false);
                    let write = self.write(&to, mip, 0, rect);
                    self.plain(r, vec![write], vec![from.clone(), to], vec![(from, mip, 1)]);
                }
                op::PASS_BEGIN => self.begin(r)?,
                op::PASS_END => self.reading = None,
                op::FRAME_STATS => self.end_frame(),
                _ => self.follow_pass(r)?,
            }
        }
        Ok(())
    }

    fn texture(&self, id: u32) -> io::Result<Arc<Texture>> {
        Ok(self.textures.get(&id).ok_or_else(|| bad("no such texture"))?.texture.clone())
    }

    fn view(&self, id: u32) -> io::Result<View> {
        self.views.get(&id).cloned().ok_or_else(|| bad("no such view"))
    }

    fn write(&self, texture: &Texture, mip: u32, layer: u32, rect: Rect) -> Write {
        let whole = rect.holds(&Rect::new([0, 0, (texture.width >> mip).max(1), (texture.height >> mip).max(1)]));
        Write { part: (texture.id, mip, layer), rect: (!whole).then_some(rect) }
    }

    /// Notes the first use of a texture in a frame.
    fn touch(&mut self, id: u32, cleared: bool) {
        if let Some(live) = self.textures.get_mut(&id)
            && live.cleared.is_none()
        {
            live.cleared = Some(cleared);
            self.used.push(id);
            if !cleared {
                live.streak = 0;
            }
        }
    }

    fn end_frame(&mut self) {
        for id in self.used.drain(..) {
            if let Some(live) = self.textures.get_mut(&id)
                && live.cleared.take() == Some(true)
            {
                live.streak += 1;
            }
        }
        if self.journal.len() >= self.compact_at.max(4000) {
            self.compact();
        }
    }

    fn is_canvas(&self, id: u32) -> bool {
        self.textures.get(&id).is_some_and(LiveTexture::canvas)
    }

    fn plain(&mut self, r: &Record, writes: Vec<Write>, textures: Vec<Arc<Texture>>, reads: Vec<(Arc<Texture>, u32, u32)>) {
        if writes.iter().all(|w| self.is_canvas(w.part.0)) {
            return;
        }
        self.keep(Kind::Plain(r.op, r.payload.into()), writes, textures, reads, Cover::Rect);
    }

    fn keep(&mut self, kind: Kind, writes: Vec<Write>, textures: Vec<Arc<Texture>>, reads: Vec<(Arc<Texture>, u32, u32)>, cover: Cover) {
        self.journal.push(Arc::new(Operation { order: self.clock, kind, textures, writes, reads, cover }));
    }

    fn begin(&mut self, r: &Record) -> io::Result<()> {
        let mut at = r.bytes(0)?.1;
        let area = Rect::new([r.u32(at)?, r.u32(at + 4)?, r.u32(at + 8)?, r.u32(at + 12)?]);
        let count = r.u32(at + 16)?;
        at += 20;
        let (mut colors, mut clears) = (Vec::new(), Vec::new());
        for _ in 0..count.min(8) {
            let view = match r.u32(at)? {
                0 => None,
                id => Some(self.view(id)?),
            };
            if let (Some(view), 1) = (&view, r.u32(at + 4)?) {
                clears.push((view.clone(), false, [r.u32(at + 8)?, r.u32(at + 12)?, r.u32(at + 16)?, r.u32(at + 20)?]));
            }
            colors.push(view);
            at += 24;
        }
        let depth = match r.u32(at)? {
            0 => None,
            id => Some(self.view(id)?),
        };
        if let (Some(view), 1) = (&depth, r.u32(at + 4)?) {
            clears.push((view.clone(), true, [r.u32(at + 8)?, 0, 0, 0]));
        }
        for (view, is_depth, value) in clears {
            let write = self.write(&view.texture, view.mip, 0, area);
            self.touch(view.texture.id, write.rect.is_none() && view.texture.mips == 1);
            if !self.is_canvas(view.texture.id) {
                let (cover, textures) = (Cover::Rect, vec![view.texture.clone()]);
                // Part of an attachment is cleared by drawing, which the page does for passes; keep the area for it.
                let kind = Kind::Attachment(view, is_depth, value);
                self.keep(kind, vec![write], textures, vec![], cover);
            }
        }
        let mut keep = false;
        for view in colors.iter().chain([&depth]).flatten() {
            self.touch(view.texture.id, false);
            keep |= !self.is_canvas(view.texture.id);
        }
        self.reading = Some(Reading { pass: Arc::new(Pass { colors, depth }), area, scissor: area, pipeline: None, bindings: Vec::new(), vertices: [None; 16], push: Box::default(), indices: None, keep });
        Ok(())
    }

    fn follow_pass(&mut self, r: &Record) -> io::Result<()> {
        let Some(mut reading) = self.reading.take() else { return Ok(()) };
        match r.op {
            op::SET_PIPE => {
                let pipeline = self.pipelines.get(&r.u32(0)?).ok_or_else(|| bad("no such pipeline"))?.clone();
                reading.bindings = vec![None; pipeline.uniforms.len()];
                reading.pipeline = Some(pipeline);
            }
            op::SET_BUFFER | op::SET_TEXTURE => {
                let slot = r.u32(0)? as usize;
                let texture = r.op == op::SET_TEXTURE;
                if texture {
                    let id = self.view(r.u32(4)?)?.texture.id;
                    self.touch(id, false);
                }
                let value = if texture { [1, r.u32(4)?, r.u32(8)?, 0] } else { [0, r.u32(4)?, r.u32(8)?, r.u32(12)?] };
                *reading.bindings.get_mut(slot).ok_or_else(|| bad("no such binding"))? = Some(value);
            }
            op::VERTEX_BUFFER => {
                *reading.vertices.get_mut(r.u32(0)? as usize).ok_or_else(|| bad("no such slot"))? = Some([r.u32(4)?, r.u32(8)?, r.u32(12)?]);
            }
            op::INDEX_BUFFER => reading.indices = Some((r.u32(0)?, r.u32(4)?)),
            op::SCISSOR => {
                // Left and bottom may lie outside, that is below 0.
                let [x, y, w, h] = [r.u32(0)? as i32 as i64, r.u32(4)? as i32 as i64, r.u32(8)? as i32 as i64, r.u32(12)? as i32 as i64];
                let clip = |v: i64| v.clamp(0, u32::MAX as i64) as u32;
                reading.scissor = Rect { x: clip(x), y: clip(y), w: clip(x + w) - clip(x).min(clip(x + w)), h: clip(y + h) - clip(y).min(clip(y + h)) }.meet(&reading.area);
            }
            op::PUSH => reading.push = r.payload.into(),
            op::SCISSOR_OFF => reading.scissor = reading.area,
            op::DRAW | op::DRAW_INDEXED if reading.keep => {
                let size = if r.op == op::DRAW { 16 } else { 20 };
                for at in (0..r.payload.len()).step_by(size) {
                    let mut p = [0; 5];
                    for k in 0..size / 4 {
                        p[k] = r.u32(at + k * 4)?;
                    }
                    if p[0] > 0 && p[1] > 0 {
                        self.draw(&reading, p, r.op == op::DRAW_INDEXED);
                    }
                }
            }
            _ => {}
        }
        self.reading = Some(reading);
        Ok(())
    }

    fn intern(&mut self, bytes: &[u8]) -> Arc<[u8]> {
        if let Some(have) = self.interned.get(bytes) {
            return have.clone();
        }
        let new: Arc<[u8]> = bytes.into();
        self.interned.insert(new.clone());
        new
    }

    /// Keeps one draw with a copy of what it reads. A draw that reads what does not exist draws nothing anywhere.
    fn draw(&mut self, reading: &Reading, mut p: [u32; 5], indexed: bool) {
        let Some(pipeline) = reading.pipeline.clone() else { return };
        let (mut key, mut same) = ([DefaultHasher::new(), DefaultHasher::new()], pipeline.opaque && reading.pass.depth.is_none());
        key[1].write_u8(1);
        let mut note = |value: &dyn Fn(&mut DefaultHasher)| key.iter_mut().for_each(value);
        note(&|h| (pipeline.vertex_hash, indexed, p[0], p[1], p[4]).hash(h));

        let indices = if indexed {
            let Some((id, size @ (2 | 4))) = reading.indices else { return };
            let (from, to) = (p[2] as usize * size as usize, (p[2] as usize + p[0] as usize) * size as usize);
            let Some(bytes) = slice(&self.buffers, id, from, to).map(<[u8]>::to_vec) else { return };
            let ends = |(low, high): (u32, u32), v: u32| (low.min(v), high.max(v));
            let span = if size == 2 {
                bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32).fold((u32::MAX, 0), ends)
            } else {
                bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).fold((u32::MAX, 0), ends)
            };
            Some((self.intern(&bytes), size, span))
        } else {
            None
        };
        let mut vertices = Vec::new();
        for &(slot, stride, per_instance) in &pipeline.vertex_buffers {
            let Some(Some([id, offset, _])) = reading.vertices.get(slot as usize) else { return };
            let first = |v: i64| v.max(0) as usize * stride as usize;
            let (from, to) = match (&indices, per_instance) {
                (Some(_), true) => (0, first(p[4] as i64 + p[1] as i64)),
                (None, true) => (0, first(p[3] as i64 + p[1] as i64)),
                (Some((_, _, (low, high))), false) => (first(p[3] as i32 as i64 + *low as i64), first(p[3] as i32 as i64 + *high as i64 + 1)),
                (None, false) => (0, first(p[2] as i64 + p[0] as i64)),
            };
            let end = (*offset as usize + to).min(self.buffers.get(id).map_or(0, |b| b.data.len()));
            let Some(bytes) = slice(&self.buffers, *id, *offset as usize + from, end).map(<[u8]>::to_vec) else { return };
            note(&|h| bytes.hash(h));
            vertices.push((slot, self.intern(&bytes)));
        }
        let mut bindings = Vec::new();
        let mut reads = Vec::new();
        for (k, bound) in reading.bindings.iter().enumerate() {
            bindings.push(match *bound {
                None => Binding::None,
                Some([0, id, offset, length]) => {
                    let Some(bytes) = slice(&self.buffers, id, offset as usize, offset as usize + length as usize).map(<[u8]>::to_vec) else { return };
                    if pipeline.vertex_uses >> k & 1 == 1 {
                        note(&|h| (k, &bytes).hash(h));
                    }
                    Binding::Buffer { bytes: self.intern(&bytes), texel: pipeline.uniforms[k] }
                }
                Some([_, id, sampler, _]) => {
                    let Some(view) = self.views.get(&id).cloned() else { return };
                    same &= pipeline.vertex_uses >> k & 1 == 0; // what it reads there may move the vertices
                    reads.push((view.texture.clone(), view.mip, view.mips));
                    Binding::Texture { view, sampler }
                }
            });
        }
        // A vertex index can place vertices, unless the mod says that this shader hides other data in its upper bits.
        note(&|h| if indices.is_some() { indices.as_ref().map(|i| (&i.0, i.2.0)).hash(h) } else { (p[2] & pipeline.index_mask).hash(h) });
        if vertices.is_empty() || !indexed {
            note(&|h| p[3].hash(h));
        }
        if let Some((_, _, (low, _))) = &indices {
            p[2] = 0;
            if !vertices.is_empty() {
                p[3] = (*low as i32).wrapping_neg() as u32; // the kept vertices start at the lowest index
            }
        }
        let targets = || reading.pass.colors.iter().chain([&reading.pass.depth]).flatten();
        let writes: Vec<Write> = targets().map(|v| self.write(&v.texture, v.mip, 0, reading.scissor)).collect();
        note(&|h| (reading.scissor, &reading.push).hash(h));
        let push = self.intern(&reading.push);
        let textures = targets().map(|v| v.texture.clone()).chain(reads.iter().map(|r| r.0.clone())).collect();
        let cover = if same { Cover::Same((key[0].finish() as u128) << 64 | key[1].finish() as u128) } else { Cover::Partly };
        let draw = Draw { pass: reading.pass.clone(), scissor: reading.scissor, pipeline, bindings: bindings.into(), push, vertices, indices: indices.map(|i| (i.0, i.1)), parameters: p };
        self.keep(Kind::Draw(Box::new(draw)), writes, textures, reads, cover);
    }

    /// Drops the operations whose results nobody can see any more.
    fn compact(&mut self) {
        /// What later operations do to a part, as seen going backwards.
        #[derive(Default)]
        struct Later {
            /// Nothing written before this point shows.
            gone: bool,
            rects: HashSet<Rect>,
            few: Vec<Rect>,
            keys: HashSet<u128>,
        }
        let mut parts: HashMap<Part, Later> = HashMap::new();
        let textures = &self.textures;
        let start = |id: u32| Later { gone: textures.get(&id).is_none_or(LiveTexture::canvas), ..Later::default() };
        let mut kept: Vec<Arc<Operation>> = Vec::new();
        for operation in self.journal.drain(..).rev() {
            let key = if let Cover::Same(key) = operation.cover { Some(key) } else { None };
            let shows = operation.writes.iter().any(|w| {
                let later = parts.entry(w.part).or_insert_with(|| start(w.part.0));
                let covered = w.rect.is_some_and(|r| later.rects.contains(&r) || later.few.iter().any(|big| big.holds(&r)));
                !later.gone && !covered && !key.is_some_and(|k| later.keys.contains(&k))
            });
            if !shows {
                continue;
            }
            for w in &operation.writes {
                let later = parts.entry(w.part).or_insert_with(|| start(w.part.0));
                match (&operation.cover, w.rect) {
                    (Cover::Rect, None) => later.gone = true,
                    (Cover::Rect, Some(rect)) => {
                        later.rects.insert(rect);
                        if later.few.len() < MOST_RECTS {
                            later.few.push(rect);
                        }
                    }
                    (Cover::Same(key), _) => drop(later.keys.insert(*key)),
                    (Cover::Partly, _) => {}
                }
            }
            for (texture, mip, mips) in &operation.reads {
                for mip in *mip..(*mip + *mips).min(texture.mips) {
                    for layer in 0..texture.layers {
                        parts.insert((texture.id, mip, layer), Later::default());
                    }
                }
            }
            kept.push(operation);
        }
        kept.reverse();
        self.journal = thin(kept);
        self.compact_at = self.journal.len() * 2;
        self.interned.retain(|bytes| Arc::strong_count(bytes) > 1);
    }

    pub fn size(&self) -> Size {
        let filled = |b: &Buffer| b.stamps.iter().filter(|s| **s > 0).count() * BLOCK;
        let plain = |o: &Arc<Operation>| if let Kind::Plain(_, bytes) = &o.kind { bytes.len() } else { size_of::<Draw>() };
        Size {
            buffers: self.buffers.values().map(filled).sum(),
            journal: self.journal.iter().map(plain).sum::<usize>() + self.interned.iter().map(|b| b.len()).sum::<usize>(),
            operations: self.journal.len(),
        }
    }
}

/// Every picture drawn from an animated atlas, such as an item's icon, keeps the frames its sprites showed at that moment.
/// Of a sprite with many such frames the first, which every one of those draws can use, and the last, which is on screen,
/// will do: an icon may then show another moment of the animation.
fn thin(operations: Vec<Arc<Operation>>) -> Vec<Arc<Operation>> {
    const MOST: u32 = 4;
    let key = |o: &Operation| match (&o.kind, &o.cover, &o.writes[..]) {
        (Kind::Draw(draw), Cover::Same(key), [write]) if draw.pipeline.sprite => Some((write.part, *key)),
        _ => None,
    };
    let mut frames: HashMap<_, (u32, u32)> = HashMap::new(); // how many there are, and how many were passed
    operations.iter().filter_map(|o| key(o)).for_each(|k| frames.entry(k).or_default().0 += 1);
    let stays = |o: &Arc<Operation>| {
        let Some((all, passed)) = key(o).and_then(|k| frames.get_mut(&k)) else { return true };
        *passed += 1;
        *all <= MOST || *passed == 1 || passed == all
    };
    operations.into_iter().filter(stays).collect()
}

/// What one page has already been given.
#[derive(Default)]
pub struct Known {
    since: u64,
    buffers: HashSet<u32>,
    textures: HashSet<u32>,
    views: HashSet<u32>,
    samplers: HashSet<u32>,
    pipelines: HashSet<u32>,
    temporary: u32,
}

impl Known {
    /// Notes that the page has followed the stream itself up to now.
    pub fn all_of(&mut self, mirror: &Mirror) {
        self.since = mirror.clock;
        self.buffers = mirror.buffers.keys().copied().collect();
        self.textures = mirror.textures.keys().copied().collect();
        self.views = mirror.views.keys().copied().collect();
        self.samplers = mirror.samplers.iter().filter(|s| s.1.1).map(|s| *s.0).collect();
        self.pipelines = mirror.pipelines.keys().copied().collect();
    }
}

fn record(out: &mut Vec<u8>, op: u32, words: &[u32], data: &[u8]) {
    let head = [op, (words.len() * 4 + data.len().next_multiple_of(4)) as u32];
    head.iter().chain(words).for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// Builds pieces of stream. What passes need is made in front of them.
struct Writer<'a> {
    known: &'a mut Known,
    send: &'a mut dyn FnMut(&[u8]) -> io::Result<()>,
    samplers: &'a HashMap<u32, Box<[u8]>>,
    before: Vec<u8>,
    body: Vec<u8>,
    /// One buffer for all the bytes that a piece's draws read, and where each block of them is.
    scratch: Vec<u8>,
    scratch_id: u32,
    places: HashMap<*const u8, u32>,
    texels: HashMap<*const u8, u32>,
    views: HashMap<Part, u32>,
    pass: Option<Arc<Pass>>,
    sent: usize,
}

impl Writer<'_> {
    fn temporary(&mut self) -> u32 {
        self.known.temporary += 1;
        TEMPORARY | self.known.temporary
    }

    fn texture(&mut self, texture: &Texture) {
        if self.known.textures.insert(texture.id) {
            record(&mut self.before, op::TEX_CREATE, &[], &texture.create);
        }
    }

    fn view(&mut self, view: &View) -> u32 {
        let key = (view.texture.id, view.mip, view.mips);
        if let Some(id) = self.views.get(&key) {
            return *id;
        }
        self.texture(&view.texture);
        let id = self.temporary();
        record(&mut self.before, op::VIEW_CREATE, &[id, key.0, key.1, key.2], &[]);
        self.views.insert(key, id);
        id
    }

    fn sampler(&mut self, id: u32) {
        if let (true, Some(create)) = (self.known.samplers.insert(id), self.samplers.get(&id)) {
            record(&mut self.before, op::SAMPLER_CREATE, &[], create);
        }
    }

    fn pipeline(&mut self, pipeline: &Pipeline) {
        if self.known.pipelines.insert(pipeline.id) {
            record(&mut self.before, op::PIPE_CREATE, &[pipeline.id, pipeline.json.len() as u32], &pipeline.json);
        }
    }

    fn place(&mut self, bytes: &Arc<[u8]>) -> u32 {
        let scratch = &mut self.scratch;
        *self.places.entry(bytes.as_ptr()).or_insert_with(|| {
            scratch.resize(scratch.len().next_multiple_of(256), 0); // the alignment that uniforms need
            scratch.extend_from_slice(bytes);
            (scratch.len() - bytes.len()) as u32
        })
    }

    fn texel(&mut self, bytes: &Arc<[u8]>) -> u32 {
        if let Some(id) = self.texels.get(&bytes.as_ptr()) {
            return *id;
        }
        let id = self.temporary();
        record(&mut self.before, op::BUF_CREATE, &[id, bytes.len() as u32], &[]);
        record(&mut self.before, op::BUF_DATA, &[id, 0, usage::TEXEL], bytes);
        self.texels.insert(bytes.as_ptr(), id);
        id
    }

    fn begin(&mut self, pass: &Pass, area: Rect, clear: Option<(bool, [u32; 4])>) {
        let mut words = vec![0, area.x, area.y, area.w, area.h, pass.colors.len() as u32]; // no label
        for color in &pass.colors {
            let id = color.as_ref().map_or(0, |v| self.view(v));
            let clear = if let Some((false, value)) = clear { Some(value) } else { None };
            words.extend([id, clear.is_some() as u32]);
            words.extend(clear.unwrap_or_default());
        }
        let id = pass.depth.as_ref().map_or(0, |v| self.view(v));
        let clear = if let Some((true, value)) = clear { Some(value[0]) } else { None };
        words.extend([id, clear.is_some() as u32, clear.unwrap_or(0)]);
        record(&mut self.body, op::PASS_BEGIN, &words, &[]);
    }

    fn end_pass(&mut self) {
        if self.pass.take().is_some() {
            record(&mut self.body, op::PASS_END, &[], &[]);
        }
    }

    fn operation(&mut self, operation: &Operation) -> io::Result<()> {
        operation.textures.iter().for_each(|t| self.texture(t));
        match &operation.kind {
            Kind::Plain(op, payload) => {
                self.end_pass();
                record(&mut self.body, *op, &[], payload);
            }
            Kind::Attachment(view, is_depth, value) => {
                self.end_pass();
                let whole = Rect { x: 0, y: 0, w: view.texture.width, h: view.texture.height };
                let (colors, depth) = if *is_depth { (vec![], Some(view.clone())) } else { (vec![Some(view.clone())], None) };
                self.begin(&Pass { colors, depth }, operation.writes[0].rect.unwrap_or(whole), Some((*is_depth, *value)));
                record(&mut self.body, op::PASS_END, &[], &[]);
            }
            Kind::Draw(draw) => self.draw(draw),
        }
        if self.before.len() + self.body.len() + self.scratch.len() > PIECE { self.flush() } else { Ok(()) }
    }

    fn draw(&mut self, draw: &Draw) {
        if self.pass.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &draw.pass)) {
            self.end_pass();
            let any = draw.pass.colors.iter().flatten().chain(&draw.pass.depth).next();
            let (w, h) = any.map_or((0, 0), |v| (v.texture.width, v.texture.height));
            self.begin(&draw.pass, Rect { x: 0, y: 0, w, h }, None);
            self.pass = Some(draw.pass.clone());
        }
        self.pipeline(&draw.pipeline);
        record(&mut self.body, op::SET_PIPE, &[draw.pipeline.id], &[]);
        for (k, binding) in draw.bindings.iter().enumerate() {
            let k = k as u32;
            match binding {
                Binding::None => {}
                Binding::Buffer { bytes, texel: true } => {
                    let id = self.texel(bytes);
                    record(&mut self.body, op::SET_BUFFER, &[k, id, 0, bytes.len() as u32], &[]);
                }
                Binding::Buffer { bytes, .. } => {
                    let at = self.place(bytes);
                    record(&mut self.body, op::SET_BUFFER, &[k, self.scratch_id, at, bytes.len() as u32], &[]);
                }
                Binding::Texture { view, sampler } => {
                    let id = self.view(view);
                    self.sampler(*sampler);
                    record(&mut self.body, op::SET_TEXTURE, &[k, id, *sampler], &[]);
                }
            }
        }
        if !draw.push.is_empty() {
            record(&mut self.body, op::PUSH, &[], &draw.push);
        }
        for (slot, bytes) in &draw.vertices {
            let at = self.place(bytes);
            record(&mut self.body, op::VERTEX_BUFFER, &[*slot, self.scratch_id, at, bytes.len() as u32], &[]);
        }
        let Rect { x, y, w, h } = draw.scissor;
        record(&mut self.body, op::SCISSOR, &[x, y, w.min(i32::MAX as u32), h.min(i32::MAX as u32)], &[]);
        let mut p = draw.parameters;
        if let Some((bytes, size)) = &draw.indices {
            p[2] = self.place(bytes) / size;
            record(&mut self.body, op::INDEX_BUFFER, &[self.scratch_id, *size], &[]);
            record(&mut self.body, op::DRAW_INDEXED, &p, &[]);
        } else {
            record(&mut self.body, op::DRAW, &p[..4], &[]);
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.end_pass();
        let mut piece = std::mem::take(&mut self.before);
        if !self.scratch.is_empty() {
            record(&mut piece, op::BUF_CREATE, &[self.scratch_id, self.scratch.len().next_multiple_of(4) as u32], &[]);
            record(&mut piece, op::BUF_DATA, &[self.scratch_id, 0, usage::VERTEX], &self.scratch);
            record(&mut self.body, op::BUF_DESTROY, &[self.scratch_id], &[]);
        }
        for id in std::mem::take(&mut self.texels).into_values() {
            record(&mut self.body, op::BUF_DESTROY, &[id], &[]);
        }
        piece.append(&mut self.body);
        self.scratch.clear();
        self.places.clear();
        self.scratch_id = self.temporary();
        if piece.is_empty() {
            return Ok(());
        }
        self.sent += piece.len();
        (self.send)(&piece)
    }
}

/// Gives a page everything it lacks as of now, in pieces. The mirror is locked only briefly at a time, so the game can go
/// on; what it changes meanwhile is for the next round. Returns how many bytes that took.
pub fn catch_up(mirror: &Mutex<Mirror>, known: &mut Known, send: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<usize> {
    let since = known.since;
    let (now, operations, samplers, live_samplers, textures, views, pipelines, buffers) = {
        let mut m = mirror.lock().unwrap();
        m.compact();
        let first = m.journal.partition_point(|o| o.order <= since);
        let samplers: HashMap<u32, Box<[u8]>> = m.samplers.iter().map(|(id, s)| (*id, s.0.clone())).collect();
        let live_samplers: Vec<u32> = m.samplers.iter().filter(|s| s.1.1).map(|s| *s.0).collect();
        let textures: Vec<Arc<Texture>> = m.textures.values().map(|t| t.texture.clone()).collect();
        let buffers: Vec<u32> = m.buffers.keys().copied().collect();
        (m.clock, m.journal[first..].to_vec(), samplers, live_samplers, textures, m.views.clone(), m.pipelines.clone(), buffers)
    };
    let mut w = Writer {
        known, send, samplers: &samplers, before: Vec::new(), body: Vec::new(), scratch: Vec::new(), scratch_id: 0,
        places: HashMap::new(), texels: HashMap::new(), views: HashMap::new(), pass: None, sent: 0,
    };
    w.scratch_id = w.temporary();
    for operation in &operations {
        w.operation(operation)?;
    }
    textures.iter().for_each(|t| w.texture(t));
    live_samplers.iter().for_each(|s| w.sampler(*s));
    for pipeline in pipelines.values() {
        w.pipeline(pipeline);
    }
    w.end_pass();
    for (id, view) in &views {
        if w.known.views.insert(*id) {
            record(&mut w.before, op::VIEW_CREATE, &[*id, view.texture.id, view.mip, view.mips], &[]);
        }
    }
    w.flush()?;
    for id in buffers {
        let mut block = 0;
        loop {
            // Copies one stretch of changed blocks, then lets the game have the mirror back.
            let m = mirror.lock().unwrap();
            let Some(buffer) = m.buffers.get(&id) else { break };
            if w.known.buffers.insert(id) {
                record(&mut w.body, op::BUF_CREATE, &[id, buffer.data.len() as u32], &[]);
            }
            let Some(from) = buffer.stamps[block..].iter().position(|s| *s > since).map(|k| block + k) else { break };
            let most = PIECE / BLOCK;
            let count = buffer.stamps[from..].iter().take(most).take_while(|s| **s > since).count();
            let bytes = &buffer.data[from * BLOCK..((from + count) * BLOCK).min(buffer.data.len())];
            record(&mut w.body, op::BUF_DATA, &[id, (from * BLOCK) as u32, buffer.usage], bytes);
            block = from + count;
            drop(m);
            if w.body.len() > PIECE {
                w.flush()?;
            }
        }
    }
    // Views come and go only here, so that nothing destroyed is still named by one.
    for id in std::mem::take(&mut w.views).into_values() {
        record(&mut w.body, op::VIEW_DESTROY, &[id], &[]);
    }
    let live: HashSet<u32> = textures.iter().map(|t| t.id).collect();
    let all: HashSet<u32> = mirror.lock().unwrap().buffers.keys().copied().collect();
    let mut gone = |have: &mut HashSet<u32>, op: u32, alive: &dyn Fn(&u32) -> bool| {
        have.retain(|id| {
            let stays = alive(id);
            if !stays {
                record(&mut w.body, op, &[*id], &[]);
            }
            stays
        })
    };
    let mut k = std::mem::take(w.known);
    gone(&mut k.views, op::VIEW_DESTROY, &|id| views.contains_key(id));
    gone(&mut k.textures, op::TEX_DESTROY, &|id| live.contains(id));
    gone(&mut k.pipelines, op::PIPE_DESTROY, &|id| pipelines.contains_key(id));
    gone(&mut k.buffers, op::BUF_DESTROY, &|id| all.contains(id));
    // Samplers that are gone stay: there are a few dozen in all.
    k.temporary = k.temporary.max(w.known.temporary);
    *w.known = k;
    w.flush()?;
    let sent = w.sent;
    known.since = now;
    Ok(sent)
}
