//! Reads {u32 bytes, SPIR-V} records on stdin and answers each with {u32 ok, u32 bytes, WGSL or error} on stdout.
mod rewrite;

use std::io::{Read, Write};

fn translate(bytes: &[u8]) -> Result<String, String> {
    let words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    let words = rewrite::rewrite(&words)?;
    // The coordinate adjustment flips Y in the vertex stage: the game renders with row 0 at the bottom, as OpenGL does.
    let options = naga::front::spv::Options { adjust_coordinate_space: true, strict_capabilities: false, block_ctx_dump_prefix: None };
    let module = naga::front::spv::Frontend::new(words.into_iter(), &options).parse().map_err(|e| format!("parse: {e:?}"))?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::default())
        .validate(&module)
        .map_err(|e| format!("validate: {}", e.emit_to_string("")))?;
    let wgsl = naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty()).map_err(|e| format!("write: {e}"))?;
    // GLSL lets textures be sampled in non-uniform control flow; WGSL rejects that unless told otherwise.
    Ok(format!("diagnostic(off, derivative_uniformity);\n{wgsl}"))
}

fn main() -> std::io::Result<()> {
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    let mut length = [0; 4];
    while input.read_exact(&mut length).is_ok() {
        let mut spirv = vec![0; u32::from_le_bytes(length) as usize];
        input.read_exact(&mut spirv)?;
        let (ok, text) = match translate(&spirv) {
            Ok(text) => (1u32, text),
            Err(text) => (0, text),
        };
        output.write_all(&ok.to_le_bytes())?;
        output.write_all(&(text.len() as u32).to_le_bytes())?;
        output.write_all(text.as_bytes())?;
        output.flush()?;
    }
    Ok(())
}
