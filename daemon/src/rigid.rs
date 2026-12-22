//! Encoder for meshes that only move. Entities, items and block entities are rebuilt on the CPU every frame, but their
//! shapes stay the same: a run of vertices is last frame's run under one affine transform. Such a run is sent as a
//! reference and a matrix of twelve 16-bit numbers. Runs that match nothing are sent as they are.
//!
//! The decoder is `web/rigid.js`. Both ends repeat the same double arithmetic on the decoder's own output, so errors
//! cannot add up, but only while every operation gives the same bits on both sides. IEEE 754 promises that for
//! + - * / and floor, and nothing else may be used in what both sides compute: not `round`, `cbrt` or `mul_add`.

/// Position f32x3, colour, uv f32x2, overlay, light, normal snorm8x4.
pub const STRIDE: usize = WORDS * 4;
const WORDS: usize = 9;
const MIN_RUN: usize = 8;
/// Vertices whose texture coordinates identify a place in a mesh.
const KEY: usize = 4;
/// The matrix acts around the run's first vertex, so its steps stay small on screen however far away the mesh is.
const STEP: f64 = 1.0 / 16384.0;
const NORMAL_ERROR: i32 = 3;
const CANDIDATES: usize = 6;
/// The most vertices of one frame; the decoder's history has the same size.
const CAPACITY: usize = 1 << 20;
/// Marks a run with its own colour, overlay and light.
const TINTED: i32 = 1 << 30;

type Vertex = [u32; WORDS];

fn vertex(words: &[u32], index: usize) -> &Vertex {
    words[index * WORDS..][..WORDS].try_into().unwrap()
}

fn vertex_mut(words: &mut [u32], index: usize) -> &mut Vertex {
    (&mut words[index * WORDS..][..WORDS]).try_into().unwrap()
}

fn position(v: &Vertex) -> [f64; 3] {
    [0, 1, 2].map(|k| f32::from_bits(v[k]) as f64)
}

/// A quarter pixel at 1080p, whatever the distance.
fn allowed([x, y, z]: [f64; 3]) -> f64 {
    (x.abs().max(y.abs()).max(z.abs()) / 4096.0).max(1.0 / 8192.0)
}

fn same_uv(a: &Vertex, b: &Vertex) -> bool {
    a[4] == b[4] && a[5] == b[5]
}

/// Colour, overlay and light: either all as in the reference, or one new set for the whole run (a mob walked into shade).
fn tint(v: &Vertex) -> [u32; 3] {
    [v[3], v[6], v[7]]
}

fn hash(words: &[u32], index: usize) -> u32 {
    let mut h = 0x811c_9dc5u32;
    for v in 0..KEY {
        let v = vertex(words, index + v);
        h = (h ^ v[4]).wrapping_mul(0x0100_0193);
        h = (h ^ v[5]).wrapping_mul(0x0100_0193);
    }
    h ^ h >> 15
}

/// Where the quads of the last frame are, by hash. Lists keep the first few places in order.
struct Index {
    heads: Vec<u32>,
    lists: Vec<List>,
}

struct List {
    hash: u32,
    next: u32,
    count: u32,
    places: [u32; CANDIDATES],
}

impl Index {
    const NONE: u32 = u32::MAX;

    fn new() -> Self {
        Self { heads: vec![Self::NONE; 1 << 14], lists: Vec::new() }
    }

    fn clear(&mut self) {
        self.heads.fill(Self::NONE);
        self.lists.clear();
    }

    fn slot(&self, hash: u32) -> usize {
        hash as usize & (self.heads.len() - 1)
    }

    fn position(&self, hash: u32) -> Option<usize> {
        let mut at = self.heads[self.slot(hash)];
        while at != Self::NONE {
            let list = &self.lists[at as usize];
            if list.hash == hash {
                return Some(at as usize);
            }
            at = list.next;
        }
        None
    }

    fn find(&self, hash: u32) -> &[u32] {
        self.position(hash).map_or(&[], |at| &self.lists[at].places[..self.lists[at].count as usize])
    }

    fn add(&mut self, hash: u32, place: u32) {
        if let Some(at) = self.position(hash) {
            let list = &mut self.lists[at];
            if (list.count as usize) < CANDIDATES {
                list.places[list.count as usize] = place;
                list.count += 1;
            }
            return;
        }
        let slot = self.slot(hash);
        let mut places = [0; CANDIDATES];
        places[0] = place;
        self.lists.push(List { hash, next: self.heads[slot], count: 1, places });
        self.heads[slot] = self.lists.len() as u32 - 1;
    }
}

struct Side {
    words: Vec<u32>,
    count: usize,
    index: Index,
}

impl Side {
    fn new() -> Self {
        // Zeroed memory is only taken from the system page by page, as it is used.
        Self { words: vec![0; CAPACITY * WORDS], count: 0, index: Index::new() }
    }
}

/// The previous and the current frame's vertices, exactly as the decoder has them.
pub struct History {
    now: Side,
    last: Side,
}

impl History {
    pub fn new() -> Self {
        Self { now: Side::new(), last: Side::new() }
    }

    pub fn end_frame(&mut self) {
        std::mem::swap(&mut self.now, &mut self.last);
        self.now.count = 0;
        self.now.index.clear();
    }

    /// A hash of the vertices the decoder makes from the last encoded write, for tests.
    pub fn check(&self, vertices: usize) -> u32 {
        let words = &self.now.words[(self.now.count - vertices) * WORDS..self.now.count * WORDS];
        words.iter().fold(0x811c_9dc5, |h, w| (h ^ w).wrapping_mul(0x0100_0193))
    }
}

type Matrix = [f64; 12];

fn round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// The affine map, in STEPs, taking four reference vertices to the current ones; None when they are too flat to define one.
fn solve(reference: [&Vertex; 4], current: [&Vertex; 4]) -> Option<Matrix> {
    let [p, q] = [reference, current].map(|v| v.map(position));
    let edge = |k: usize| [0, 1, 2].map(|axis| p[k][axis] - p[0][axis]);
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b, c) = (edge(1), edge(2), edge(3));
    let (bc, ca, ab) = (cross(b, c), cross(c, a), cross(a, b));
    let det = dot(a, bc);
    let scale = (dot(a, a) * dot(b, b) * dot(c, c)).sqrt();
    if scale == 0.0 || det.abs() <= scale * 0.01 || !det.is_finite() {
        return None;
    }
    let mut m = [0.0; 12];
    for k in 0..3 {
        let [d1, d2, d3] = [1, 2, 3].map(|i| q[i][k] - q[0][k]);
        for axis in 0..3 {
            m[k * 4 + axis] = (d1 * bc[axis] + d2 * ca[axis] + d3 * ab[axis]) / det / STEP;
        }
        m[k * 4 + 3] = (q[0][k] - p[0][k]) / STEP;
    }
    m = m.map(round);
    m.iter().all(|v| v.abs() < 32768.0).then_some(m)
}

/// The cube root by Newton's method, which needs only operations that give the same bits everywhere.
fn cube_root(d: f64) -> f64 {
    if d == 0.0 {
        return 1.0;
    }
    let step = |y: f64| (y + y + d / (y * y)) / 3.0;
    let mut y = step(16384.0); // the answer for a mesh that keeps its size; from here on, steps only go down
    loop {
        let next = step(y);
        if next >= y {
            return y;
        }
        y = next;
    }
}

/// Moves a run's reference vertices, exactly as the decoder does it.
struct Mover {
    m: Matrix,
    centre: [f64; 3],
    length: f64,
    tint: Option<[u32; 3]>,
    /// The last normal and what became of it: the vertices of a quad share theirs.
    normal: (u32, u32),
}

impl Mover {
    fn new(m: Matrix, first: &Vertex, tint: Option<[u32; 3]>) -> Self {
        let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8]);
        let mut mover = Self { m, centre: position(first), length: cube_root(det.abs()), tint, normal: (0, 0) };
        mover.normal = (first[8], mover.turn(first[8]));
        mover
    }

    fn turn(&self, normal: u32) -> u32 {
        let m = &self.m;
        let [a, b, c] = [0, 8, 16].map(|shift| (normal >> shift) as i8 as f64);
        let part = |row: usize| (round((m[row] * a + m[row + 1] * b + m[row + 2] * c) / self.length) as i32).clamp(-127, 127) as u32 & 255;
        part(0) | part(4) << 8 | part(8) << 16 | normal & 0xff00_0000
    }

    #[inline(always)]
    fn apply(&mut self, from: &Vertex, to: &mut Vertex) {
        let (m, c, p) = (&self.m, self.centre, position(from));
        let (x, y, z) = ((p[0] - c[0]) * STEP, (p[1] - c[1]) * STEP, (p[2] - c[2]) * STEP);
        let axis = |row: usize, centre: f64| ((m[row] * x + m[row + 1] * y + m[row + 2] * z + m[row + 3] * STEP + centre) as f32).to_bits();
        if from[8] != self.normal.0 {
            self.normal = (from[8], self.turn(from[8]));
        }
        let [colour, overlay, light] = self.tint.unwrap_or([from[3], from[6], from[7]]);
        *to = [axis(0, c[0]), axis(4, c[1]), axis(8, c[2]), colour, from[4], from[5], overlay, light, self.normal.1];
    }
}

/// Whether a moved vertex is close enough to the real one. Normals differ by at most NORMAL_ERROR a component.
fn close(moved: &Vertex, real: &Vertex) -> bool {
    let (a, b) = (position(moved), position(real));
    let slack = allowed(b);
    (0..3).all(|k| (a[k] - b[k]).abs() < slack)
        && (moved[8] == real[8] || [0, 8, 16].iter().all(|shift| ((moved[8] >> shift) as i8 as i32 - (real[8] >> shift) as i8 as i32).abs() <= NORMAL_ERROR))
}

/// What the decoder needs to rebuild one write.
#[derive(Default)]
pub struct Encoded {
    /// Pairs (run, reference): the run's vertex count and first reference vertex, or -1 for raw vertices.
    pub control: Vec<i32>,
    /// Twelve for each reference.
    pub matrices: Vec<i16>,
    /// Three for each run marked TINTED.
    pub tints: Vec<u32>,
    pub raw: Vec<u32>,
}

impl Encoded {
    fn clear(&mut self) {
        self.control.clear();
        self.matrices.clear();
        self.tints.clear();
        self.raw.clear();
    }

    fn raw(&mut self, words: &[u32], now: &mut Side, from: usize, to: usize) {
        if from == to {
            return;
        }
        let run = &words[from * WORDS..to * WORDS];
        self.control.extend([(to - from) as i32, -1]);
        self.raw.extend_from_slice(run);
        now.words[(now.count + from) * WORDS..][..run.len()].copy_from_slice(run);
    }
}

/// Encodes whole vertices. Only the ranges, [from, to) in vertices and in order, hold vertices of this layout: they may
/// come out moved by less than anyone can see. Everything else in the buffer is kept bit for bit.
/// Returns false, with nothing changed, when the frame has no room left; the write must then be sent as it is.
pub fn encode(history: &mut History, words: &[u32], ranges: &[(usize, usize)], out: &mut Encoded) -> bool {
    let History { now, last } = history;
    let count = words.len() / WORDS;
    if now.count + count > CAPACITY {
        return false;
    }
    out.clear();
    let base = now.count;
    let (mut i, mut raw_from) = (0, 0);
    let mut expect: Option<usize> = None; // where the reference goes on if the next run follows the last one
    for &(from, limit) in ranges {
        i = i.max(from);
        while i + MIN_RUN <= limit {
            let mut candidates = [0; CANDIDATES];
            let mut found = 0;
            for r in expect.into_iter().chain(last.index.find(hash(words, i)).iter().map(|&r| r as usize).filter(|&r| Some(r) != expect)).take(CANDIDATES) {
                candidates[found] = r;
                found += 1;
            }
            let head = tint(vertex(words, i));
            let mut best: Option<(usize, usize, Mover)> = None;
            let mut written = usize::MAX; // the candidate whose vertices are in place now
            for &r in &candidates[..found] {
                // Pick four vertices that span space, from the first ones that still match.
                let most = 24.min(limit - i).min(last.count.saturating_sub(r));
                let shared = (0..most).take_while(|&n| same_uv(vertex(words, i + n), vertex(&last.words, r + n))).count();
                if shared < MIN_RUN {
                    continue;
                }
                let solved = [[0, 1, 3, 4], [0, 1, 3, 5], [0, 1, 3, 6], [0, 1, 3, 7], [0, 1, 3, 9], [0, 1, 3, 11]]
                    .into_iter()
                    .take_while(|picks| picks[3] < shared)
                    .find_map(|picks| solve(picks.map(|k| vertex(&last.words, r + k)), picks.map(|k| vertex(words, i + k))));
                let Some(m) = solved else { continue };
                let first = vertex(&last.words, r);
                let new_tint = (tint(first) != head).then_some(head);
                let mut mover = Mover::new(m, first, new_tint);
                let most = (limit - i).min(last.count - r);
                let current = words[i * WORDS..].chunks_exact(WORDS);
                let reference = last.words[r * WORDS..].chunks_exact(WORDS);
                let target = now.words[(base + i) * WORDS..].chunks_exact_mut(WORDS);
                let mut n = 0;
                for ((real, from), to) in current.zip(reference).zip(target).take(most) {
                    let (real, from): (&Vertex, &Vertex) = (real.try_into().unwrap(), from.try_into().unwrap());
                    let to: &mut Vertex = to.try_into().unwrap();
                    if !same_uv(real, from) || tint(real) != new_tint.unwrap_or(tint(from)) {
                        break;
                    }
                    mover.apply(from, to);
                    if !close(to, real) {
                        break;
                    }
                    n += 1;
                }
                written = r;
                n &= !3; // whole quads
                if n > best.as_ref().map_or(0, |b| b.0) {
                    best = Some((n, r, mover));
                }
                if Some(r) == expect && n >= 24 {
                    break;
                }
            }
            let Some((run, source, mut mover)) = best.filter(|b| b.0 >= MIN_RUN) else {
                i += 4;
                expect = expect.map(|e| e + 4);
                continue;
            };
            out.raw(words, now, raw_from, i);
            if written != source {
                for n in 0..run {
                    mover.apply(vertex(&last.words, source + n), vertex_mut(&mut now.words, base + i + n));
                }
            }
            out.control.extend([if mover.tint.is_some() { run as i32 | TINTED } else { run as i32 }, source as i32]);
            out.tints.extend(mover.tint.into_iter().flatten());
            out.matrices.extend(mover.m.iter().map(|&v| v as i16));
            i += run;
            raw_from = i;
            expect = Some(source + run);
        }
    }
    out.raw(words, now, raw_from, count);
    // Index this frame's quads for the next one.
    for &(from, limit) in ranges {
        for v in (from..).step_by(KEY).take_while(|v| v + KEY <= limit) {
            let hash = hash(&now.words, base + v);
            now.index.add(hash, (base + v) as u32);
        }
    }
    now.count += count;
    true
}
