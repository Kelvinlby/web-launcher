//! Turns the game's SPIR-V into WGSL.
mod rewrite;

use naga::{back::wgsl, front::spv, valid};

pub struct Shader {
    pub wgsl: String,
    /// A bit for each binding it reads.
    pub uses: u64,
    /// It can leave out pixels.
    pub discards: bool,
}

/// The shader, or why there is none.
pub fn translate(spirv: &[u8]) -> Result<Shader, String> {
    // Mods bring their own shaders, and one that trips an assertion must not end the session.
    std::panic::catch_unwind(|| convert(spirv)).unwrap_or_else(|_| Err("the translator panicked".into()))
}

fn convert(spirv: &[u8]) -> Result<Shader, String> {
    let words: Vec<u32> = spirv.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    let words = rewrite::rewrite(&words)?;
    // The coordinate adjustment flips Y in the vertex stage: the game renders with row 0 at the bottom, as OpenGL does.
    let options = spv::Options { adjust_coordinate_space: true, strict_capabilities: false, block_ctx_dump_prefix: None };
    let module = spv::Frontend::new(words.into_iter(), &options).parse().map_err(|e| format!("parse: {e:?}"))?;
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::default())
        .validate(&module)
        .map_err(|e| format!("validate: {}", e.emit_to_string("")))?;
    let text = wgsl::write_string(&module, &info, wgsl::WriterFlags::empty()).map_err(|e| format!("write: {e}"))?;
    // GLSL lets textures be sampled in non-uniform control flow; WGSL rejects that unless told otherwise.
    let wgsl = format!("diagnostic(off, derivative_uniformity);\n{text}");
    let entry = info.get_entry_point(0);
    let used = module.global_variables.iter().filter(|(handle, _)| !entry[*handle].is_empty());
    let uses = used.filter_map(|(_, v)| v.binding).fold(0, |bits, b| bits | 1u64.checked_shl(b.binding).unwrap_or(0));
    Ok(Shader { wgsl, uses, discards: entry.may_kill })
}
