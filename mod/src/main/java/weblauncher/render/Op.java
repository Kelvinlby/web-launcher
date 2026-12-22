package weblauncher.render;

/** Stream opcodes. Each record is {u32 op, u32 payloadBytes, payload padded to 4}. Mirrored in daemon/src/protocol.rs and web/renderer.js. */
final class Op {
	static final int BUF_CREATE = 1, BUF_DATA = 2, BUF_DESTROY = 4;
	static final int TEX_CREATE = 5, TEX_DATA = 6, TEX_DESTROY = 7, VIEW_CREATE = 8, VIEW_DESTROY = 9;
	static final int SAMPLER_CREATE = 10, SAMPLER_DESTROY = 11, PIPE_CREATE = 12, PIPE_DESTROY = 13;
	static final int PASS_BEGIN = 14, PASS_END = 15, SET_PIPE = 16, SET_BUFFER = 17, SET_TEXTURE = 18, PUSH = 19;
	static final int SCISSOR = 20, SCISSOR_OFF = 21, VERTEX_BUFFER = 22, INDEX_BUFFER = 23;
	static final int DRAW_INDEXED = 24, DRAW = 25;
	static final int CLEAR_COLOR = 26, CLEAR_DEPTH = 27, CLEAR_REGION = 28, TEX_COPY = 29;
	static final int PRESENT = 30, FRAME_STATS = 31, MARK = 32, CAMERA = 33;

	private Op() {
	}
}
