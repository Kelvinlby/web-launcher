//! Stands in for the browser and reports what each benchmark scene costs: bandwidth, render-thread CPU and our own work.
use crate::mirror::{Known, Mirror, catch_up};
use crate::packer::{Pipe, Sent};
use crate::protocol::{op, read_chunk, records};
use serde_json::json;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Default)]
pub struct Options {
    /// Where to write the results as JSON.
    pub report: Option<PathBuf>,
    /// Keeps the game's own stream, for replaying it later.
    pub capture: Option<PathBuf>,
    /// Keeps what the browser would get.
    pub out: Option<PathBuf>,
    /// Adds CHECK records to it, which tests/decode.mjs verifies.
    pub check: bool,
    /// Writes `out` as for a page that joins after this many frames, in two rounds twenty frames apart.
    pub join: Option<u32>,
}

#[derive(Default)]
struct Scene {
    name: String,
    raw: usize,
    sent: usize,
    /// Per frame, in milliseconds.
    cpu: Vec<f64>,
    wall: Vec<f64>,
    encode: Vec<f64>,
    pack: Vec<f64>,
    compress: Vec<f64>,
}

fn quantile(values: &[f64], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(((sorted.len() as f64 * q) as usize).min(sorted.len().saturating_sub(1))).copied().unwrap_or(0.0)
}

impl Scene {
    fn frames(&self) -> f64 {
        self.wall.len() as f64
    }

    fn fps(&self) -> f64 {
        self.frames() / self.wall.iter().sum::<f64>() * 1000.0
    }

    /// Bandwidth as if the game had kept 60 fps, so that runs compare.
    fn mbps(&self) -> f64 {
        self.sent as f64 * 8.0 * 60.0 / self.frames() / 1e6
    }

    fn row(&self) -> String {
        let pair = |v: &[f64]| format!("{:6.2} /{:6.2}", quantile(v, 0.5), quantile(v, 0.95));
        format!("{:<17}{:>6}{:>7.1}{:>8.1}  {}  {}  {}  {}", self.name, self.wall.len(), self.fps(), self.mbps(), pair(&self.cpu), pair(&self.encode), pair(&self.pack), pair(&self.compress))
    }

    fn json(&self) -> serde_json::Value {
        let pair = |v: &[f64]| json!({"p50": quantile(v, 0.5), "p95": quantile(v, 0.95)});
        json!({"scene": self.name, "frames": self.wall.len(), "fps": self.fps(), "mbpsAt60": self.mbps(), "rawBytes": self.raw, "sentBytes": self.sent,
            "renderThreadMs": pair(&self.cpu), "codecMs": pair(&self.encode), "packMs": pair(&self.pack), "zstdMs": pair(&self.compress)})
    }
}

pub fn run(mut source: impl Read, options: &Options) -> io::Result<()> {
    let mut pipe = Pipe::new(options.check)?;
    let mut out = options.out.as_ref().map(File::create).transpose()?.map(BufWriter::new);
    let mut capture = match &options.capture {
        Some(path) => {
            let mut encoder = zstd::stream::write::Encoder::new(File::create(path)?, 1)?;
            encoder.window_log(24)?;
            Some(encoder)
        }
        None => None,
    };
    println!("{:<17}{:>6}{:>7}{:>8}  {:<14}  {:<14}  {:<14}  {:<14}", "scene", "frames", "fps", "Mbps@60", "render thread", "codec alone", "whole packing", "zstd");
    let mut scenes = vec![Scene { name: "startup".into(), ..Scene::default() }];
    let (mut chunk, mut encoded, mut pending) = (Vec::new(), pipe.packer.encoding, [0.0; 3]);
    let (mirror, mut known, mut frames, mut largest) = (Mutex::new(Mirror::default()), Known::default(), 0, Default::default());
    while read_chunk(&mut source, &mut chunk)? {
        if let Some(capture) = &mut capture {
            capture.write_all(&(chunk.len() as u32).to_le_bytes())?;
            capture.write_all(&chunk)?;
        }
        let joined = options.join.is_none_or(|at| frames >= at + 20);
        let Sent { data, packing, compressing } = pipe.send(&chunk, &mirror, joined)?;
        if let (Some(out), true) = (&mut out, joined) {
            out.write_all(&data)?;
        }
        let encoding = pipe.packer.encoding - encoded;
        encoded = pipe.packer.encoding;
        // A frame can take several chunks; its cost is theirs together.
        for (sum, part) in pending.iter_mut().zip([encoding, packing, compressing]) {
            *sum += part.as_secs_f64() * 1000.0;
        }
        let scene = scenes.last_mut().unwrap();
        scene.raw += chunk.len();
        scene.sent += data.len();
        let mut list = Vec::new();
        records(&chunk, &mut list)?;
        let mut next = None;
        for r in &list {
            if r.op == op::MARK {
                next = Some(r.text(0)?.to_string());
            } else if r.op == op::FRAME_STATS {
                scene.cpu.push(r.u32(0)? as f64 / 1000.0);
                scene.wall.push(r.u32(4)? as f64 / 1000.0);
                let [encode, pack, compress] = std::mem::take(&mut pending);
                scene.encode.push(encode);
                scene.pack.push(pack);
                scene.compress.push(compress);
            }
        }
        if list.iter().any(|r| r.op == op::FRAME_STATS) {
            frames += 1;
            if frames % 100 == 0 {
                largest = std::cmp::max_by_key(largest, mirror.lock().unwrap().size(), |s: &crate::mirror::Size| s.buffers + s.journal);
            }
            if let (Some(at), Some(out)) = (options.join, &mut out)
                && (frames == at || frames == at + 20)
            {
                let start = std::time::Instant::now();
                let mut compressed = 0;
                let sent = catch_up(&mirror, &mut known, &mut |piece| {
                    let data = pipe.compress(piece)?;
                    compressed += data.len();
                    out.write_all(&data)
                })?;
                println!("joining at frame {frames}: {:.1} MB, {:.1} MB compressed, {:.0} ms", sent as f64 / 1e6, compressed as f64 / 1e6, start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        if let Some(name) = next {
            finish(scene);
            scenes.push(Scene { name, ..Scene::default() });
        }
    }
    finish(scenes.last().unwrap());
    println!("remembered at most {:.0} MB of buffers and {} operations with {:.0} MB", largest.buffers as f64 / 1e6, largest.operations, largest.journal as f64 / 1e6);
    if let Some(mut out) = out {
        out.write_all(&pipe.finish()?)?;
        out.flush()?;
    }
    if let Some(capture) = capture {
        capture.finish()?;
    }
    if let Some(report) = &options.report {
        let list: Vec<_> = scenes.iter().filter(|s| !s.wall.is_empty()).map(Scene::json).collect();
        std::fs::write(report, serde_json::to_string_pretty(&list)?)?;
    }
    Ok(())
}

fn finish(scene: &Scene) {
    if !scene.wall.is_empty() {
        println!("{}", scene.row());
    }
}
