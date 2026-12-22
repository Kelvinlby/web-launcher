//! Rewrites Minecraft's SPIR-V (unoptimised shaderc output, all resources in set 0) into what WebGPU can express:
//! - a combined image sampler at binding b becomes a texture at b and a sampler at b + SAMPLER_OFFSET
//! - a texel buffer becomes a TEXEL_WIDTH wide 2D texture
//! - push constants become a uniform buffer at PUSH_BINDING
use std::collections::{HashMap, HashSet};

pub const SAMPLER_OFFSET: u32 = 32;
pub const PUSH_BINDING: u32 = 31;
pub const TEXEL_WIDTH: u32 = 1024;

const NAME: u32 = 5;
const LINE: u32 = 8;
const NO_LINE: u32 = 317;
const TYPE_INT: u32 = 21;
const TYPE_VECTOR: u32 = 23;
const TYPE_IMAGE: u32 = 25;
const TYPE_SAMPLER: u32 = 26;
const TYPE_SAMPLED_IMAGE: u32 = 27;
const TYPE_POINTER: u32 = 32;
const TYPE_FUNCTION: u32 = 33;
const CONSTANT: u32 = 43;
const FUNCTION: u32 = 54;
const FUNCTION_PARAMETER: u32 = 55;
const FUNCTION_CALL: u32 = 57;
const VARIABLE: u32 = 59;
const LOAD: u32 = 61;
const DECORATE: u32 = 71;
const COMPOSITE_CONSTRUCT: u32 = 80;
const SAMPLED_IMAGE: u32 = 86;
const IMAGE_FETCH: u32 = 95;
const IMAGE: u32 = 100;
const S_DIV: u32 = 135;
const S_REM: u32 = 138;
const CAPABILITY: u32 = 17;

const UNIFORM_CONSTANT: u32 = 0;
const UNIFORM: u32 = 2;
const PUSH_CONSTANT: u32 = 9;
const DEC_BINDING: u32 = 33;
const DEC_SET: u32 = 34;

struct Out(Vec<u32>);

impl Out {
    fn op(&mut self, op: u32, operands: &[u32]) {
        self.0.push((operands.len() as u32 + 1) << 16 | op);
        self.0.extend_from_slice(operands);
    }
}

pub fn rewrite(words: &[u32]) -> Result<Vec<u32>, String> {
    if words.len() < 5 || words[0] != 0x0723_0203 {
        return Err("not SPIR-V".into());
    }
    let mut instructions = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let length = (words[at] >> 16) as usize;
        if length == 0 || at + length > words.len() {
            return Err("truncated instruction".into());
        }
        let op = words[at] & 0xffff;
        if op != LINE && op != NO_LINE {
            instructions.push((op, &words[at + 1..at + length]));
        }
        at += length;
    }

    let mut bound = words[3];
    let mut fresh = || {
        bound += 1;
        bound - 1
    };

    // Facts about the module, gathered first because uses come before some of them.
    let mut buffer_images = HashSet::new();
    let mut combined = HashMap::new(); // sampled image type -> image type
    let mut combined_pointers = HashMap::new(); // pointer type -> sampled image type
    let mut split = HashMap::new(); // combined pointer value -> its sampler pointer
    let mut buffer_pointers = HashSet::new();
    let mut push = Vec::new();
    let (mut int, mut ivec2, mut sampler) = (None, None, None);
    for (op, w) in &instructions {
        match *op {
            TYPE_INT if w[1] == 32 && w[2] == 1 => int = Some(w[0]),
            TYPE_VECTOR if Some(w[1]) == int && w[2] == 2 => ivec2 = Some(w[0]),
            TYPE_SAMPLER => sampler = Some(w[0]),
            TYPE_IMAGE if w[2] == 5 => {
                buffer_images.insert(w[0]);
            }
            TYPE_SAMPLED_IMAGE => {
                combined.insert(w[0], w[1]);
            }
            TYPE_POINTER if combined.contains_key(&w[2]) => {
                combined_pointers.insert(w[0], w[2]);
            }
            VARIABLE | FUNCTION_PARAMETER if combined_pointers.contains_key(&w[0]) => {
                if buffer_images.contains(&combined[&combined_pointers[&w[0]]]) {
                    buffer_pointers.insert(w[1]);
                } else {
                    split.insert(w[1], fresh());
                }
            }
            VARIABLE if w[2] == PUSH_CONSTANT => push.push(w[1]),
            _ => {}
        }
    }
    let sampler_type = sampler.unwrap_or_else(&mut fresh);
    let sampler_pointer = fresh();
    let is_buffer_pointer = |ty: &u32| buffer_images.contains(&combined[&combined_pointers[ty]]);

    let mut out = Out(words[..5].to_vec());
    let mut alias: HashMap<u32, u32> = HashMap::new(); // values of buffer images, which have no sampler to couple with
    let (mut decorated, mut sampler_declared, mut constants) = (false, false, None);
    for (op, w) in &instructions {
        let (op, w) = (*op, *w);
        // New decorations go in front of the first type; that is the end of the annotation section.
        if !decorated && (19..=39).contains(&op) {
            decorated = true;
            for id in &push {
                out.op(DECORATE, &[*id, DEC_SET, 0]);
                out.op(DECORATE, &[*id, DEC_BINDING, PUSH_BINDING]);
            }
        }
        // The constants texel fetches need, once every type is known and before the first function.
        if op == FUNCTION && constants.is_none() && !buffer_images.is_empty() {
            let int = int.ok_or("texel buffer without int")?;
            let vector = ivec2.unwrap_or_else(|| {
                let id = fresh();
                out.op(TYPE_VECTOR, &[id, int, 2]);
                id
            });
            let (width, zero) = (fresh(), fresh());
            out.op(CONSTANT, &[int, width, TEXEL_WIDTH]);
            out.op(CONSTANT, &[int, zero, 0]);
            constants = Some((int, vector, width, zero));
        }
        match op {
            CAPABILITY if w[0] == 46 || w[0] == 47 => {}
            NAME => out.op(op, w),
            DECORATE => {
                out.op(op, w);
                if let Some(id) = split.get(&w[0]) {
                    match w[1] {
                        DEC_BINDING => out.op(DECORATE, &[*id, DEC_BINDING, w[2] + SAMPLER_OFFSET]),
                        DEC_SET => out.op(DECORATE, &[*id, DEC_SET, w[2]]),
                        _ => {}
                    }
                }
            }
            TYPE_IMAGE if w[2] == 5 => {
                let mut image = w.to_vec();
                image[2] = 1;
                image[7] = 0; // format is only meaningful for storage images
                out.op(op, &image);
            }
            TYPE_SAMPLED_IMAGE => {
                if !buffer_images.contains(&w[1]) {
                    out.op(op, w);
                }
                if !sampler_declared {
                    sampler_declared = true;
                    if sampler.is_none() {
                        out.op(TYPE_SAMPLER, &[sampler_type]);
                    }
                    out.op(TYPE_POINTER, &[sampler_pointer, UNIFORM_CONSTANT, sampler_type]);
                }
            }
            TYPE_POINTER if combined_pointers.contains_key(&w[0]) => out.op(op, &[w[0], w[1], combined[&w[2]]]),
            TYPE_POINTER if w[1] == PUSH_CONSTANT => out.op(op, &[w[0], UNIFORM, w[2]]),
            TYPE_FUNCTION => {
                let mut f = w[..2].to_vec();
                for ty in &w[2..] {
                    f.push(*ty);
                    if combined_pointers.contains_key(ty) && !is_buffer_pointer(ty) {
                        f.push(sampler_pointer);
                    }
                }
                out.op(op, &f);
            }
            VARIABLE if w[2] == PUSH_CONSTANT => out.op(op, &[w[0], w[1], UNIFORM]),
            VARIABLE | FUNCTION_PARAMETER if split.contains_key(&w[1]) => {
                out.op(op, w);
                let mut second = w.to_vec();
                second[0] = sampler_pointer;
                second[1] = split[&w[1]];
                out.op(op, &second);
            }
            LOAD if split.contains_key(&w[2]) => {
                let (image, sampler) = (fresh(), fresh());
                out.op(LOAD, &[combined[&w[0]], image, w[2]]);
                out.op(LOAD, &[sampler_type, sampler, split[&w[2]]]);
                out.op(SAMPLED_IMAGE, &[w[0], w[1], image, sampler]);
            }
            LOAD if buffer_pointers.contains(&w[2]) => {
                out.op(LOAD, &[combined[&w[0]], w[1], w[2]]);
                alias.insert(w[1], w[1]);
            }
            IMAGE if alias.contains_key(&w[2]) => {
                let source = alias[&w[2]];
                alias.insert(w[1], source);
            }
            IMAGE_FETCH if alias.contains_key(&w[2]) => {
                let (int, vector, width, zero) = constants.ok_or("texel fetch outside a function")?;
                let (x, y, xy) = (fresh(), fresh(), fresh());
                out.op(S_REM, &[int, x, w[3], width]);
                out.op(S_DIV, &[int, y, w[3], width]);
                out.op(COMPOSITE_CONSTRUCT, &[vector, xy, x, y]);
                out.op(IMAGE_FETCH, &[w[0], w[1], alias[&w[2]], xy, 2, zero]);
            }
            FUNCTION_CALL => {
                let mut call = w[..3].to_vec();
                for argument in &w[3..] {
                    call.push(*argument);
                    call.extend(split.get(argument));
                }
                out.op(op, &call);
            }
            _ => out.op(op, w),
        }
    }
    out.0[3] = bound;
    Ok(out.0)
}
