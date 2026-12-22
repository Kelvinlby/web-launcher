package weblauncher.render;

import com.mojang.renderpearl.api.buffers.GpuBuffer;
import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import com.mojang.renderpearl.api.commands.GpuQueryPool;
import com.mojang.renderpearl.api.pipeline.IndexType;
import com.mojang.renderpearl.backend.api.BackendRenderPipeline;
import com.mojang.renderpearl.backend.api.RenderPassBackend;
import com.mojang.renderpearl.util.TextureViewAndSampler;
import java.nio.ByteBuffer;
import java.nio.IntBuffer;
import java.util.Arrays;
import java.util.function.Supplier;
import org.jspecify.annotations.Nullable;
import org.lwjgl.PointerBuffer;
import org.lwjgl.system.MemoryUtil;

/** Bindings are kept until a draw needs them, then sent if they changed. Indirect and multi draws become plain draws. */
final class RemoteRenderPass implements RenderPassBackend {
	private static final int VERTEX = GpuBuffer.USAGE_VERTEX, INDEX = GpuBuffer.USAGE_INDEX;
	private final Stream stream;
	private RemoteDevice.@Nullable Pipeline pipeline;
	private final @Nullable GpuBufferSlice[] vertexBuffers = new GpuBufferSlice[16];
	private int vertexDirty;
	private @Nullable GpuBuffer indexBuffer;
	private IndexType indexType = IndexType.INT;
	private boolean indexDirty;
	private @Nullable Object[] uniforms = new Object[0];
	private boolean[] uniformDirty = new boolean[0];

	RemoteRenderPass(Stream stream) {
		this.stream = stream;
	}

	@Override
	public void pushDebugGroup(Supplier<String> label) {
	}

	@Override
	public void popDebugGroup() {
	}

	@Override
	public void setPipeline(BackendRenderPipeline next) {
		if (next == this.pipeline) return;
		this.pipeline = (RemoteDevice.Pipeline) next;
		this.uniforms = new Object[this.pipeline.uniforms];
		this.uniformDirty = new boolean[this.pipeline.uniforms];
		this.stream.begin(Op.SET_PIPE).i(this.pipeline.id).end();
	}

	@Override
	public void setUniform(int index, @Nullable Object value) {
		this.uniforms[index] = value;
		this.uniformDirty[index] = true;
	}

	@Override
	public void pushConstants(ByteBuffer value) {
		this.stream.begin(Op.PUSH).mem(MemoryUtil.memAddress(value), value.remaining()).end();
	}

	@Override
	public void enableScissor(int x, int y, int width, int height) {
		this.stream.begin(Op.SCISSOR).i(x).i(y).i(width).i(height).end();
	}

	@Override
	public void disableScissor() {
		this.stream.begin(Op.SCISSOR_OFF).end();
	}

	@Override
	public void setVertexBuffer(int slot, @Nullable GpuBufferSlice buffer) {
		if (buffer != null && buffer.equals(this.vertexBuffers[slot])) return;
		this.vertexBuffers[slot] = buffer;
		this.vertexDirty |= 1 << slot;
	}

	@Override
	public void setIndexBuffer(GpuBuffer buffer, IndexType type) {
		if (buffer == this.indexBuffer && type == this.indexType) return;
		this.indexBuffer = buffer;
		this.indexType = type;
		this.indexDirty = true;
	}

	private void prepare(boolean indexed) {
		for (int slot = 0; this.vertexDirty >> slot != 0; slot++) {
			if ((this.vertexDirty >> slot & 1) == 0) continue;
			GpuBufferSlice slice = this.vertexBuffers[slot];
			if (slice == null) continue;
			Storage storage = ((RemoteBuffer) slice.buffer()).storage;
			storage.sync(slice.offset(), slice.length(), VERTEX);
			this.stream.begin(Op.VERTEX_BUFFER).i(slot).i(storage.id).i((int) slice.offset()).i((int) slice.length()).end();
		}
		this.vertexDirty = 0;
		if (indexed && this.indexDirty) {
			this.indexDirty = false;
			Storage storage = ((RemoteBuffer) this.indexBuffer).storage;
			storage.sync(0, storage.size, INDEX);
			this.stream.begin(Op.INDEX_BUFFER).i(storage.id).i(this.indexType.bytes).end();
		}
		for (int i = 0; i < this.uniforms.length; i++) {
			if (!this.uniformDirty[i]) continue;
			this.uniformDirty[i] = false;
			if (this.uniforms[i] instanceof GpuBufferSlice slice) {
				RemoteBuffer buffer = (RemoteBuffer) slice.buffer();
				buffer.storage.sync(slice.offset(), slice.length(), buffer.usage() & (GpuBuffer.USAGE_UNIFORM | GpuBuffer.USAGE_UNIFORM_TEXEL_BUFFER));
				this.stream.begin(Op.SET_BUFFER).i(i).i(buffer.storage.id).i((int) slice.offset()).i((int) slice.length()).end();
			} else if (this.uniforms[i] instanceof TextureViewAndSampler texture) {
				this.stream.begin(Op.SET_TEXTURE).i(i).i(((RemoteDevice.View) texture.view()).id).i(((RemoteDevice.Sampler) texture.sampler()).id).end();
			}
		}
	}

	@Override
	public void drawIndexed(int indexCount, int instanceCount, int firstIndex, int vertexOffset, int firstInstance) {
		this.prepare(true);
		this.stream.begin(Op.DRAW_INDEXED).i(indexCount).i(instanceCount).i(firstIndex).i(vertexOffset).i(firstInstance).end();
	}

	@Override
	public void draw(int vertexCount, int instanceCount, int firstVertex, int firstInstance) {
		this.prepare(false);
		this.stream.begin(Op.DRAW).i(vertexCount).i(instanceCount).i(firstVertex).i(firstInstance).end();
	}

	@Override
	public void multiDrawIndexed(PointerBuffer firstIndexOffsets, IntBuffer indexCounts, IntBuffer vertexOffsets, int drawCount) {
		this.prepare(true);
		this.stream.begin(Op.DRAW_INDEXED);
		for (int i = 0; i < drawCount; i++) {
			this.stream.i(indexCounts.get(indexCounts.position() + i)).i(1)
				.i((int) (firstIndexOffsets.get(firstIndexOffsets.position() + i) / this.indexType.bytes)).i(vertexOffsets.get(vertexOffsets.position() + i)).i(0);
		}
		this.stream.end();
	}

	@Override
	public void multiDraw(IntBuffer firstVertices, IntBuffer vertexCounts, int drawCount) {
		this.prepare(false);
		this.stream.begin(Op.DRAW);
		for (int i = 0; i < drawCount; i++) {
			this.stream.i(vertexCounts.get(vertexCounts.position() + i)).i(1).i(firstVertices.get(firstVertices.position() + i)).i(0);
		}
		this.stream.end();
	}

	/** The commands were written by the CPU, so they are read back from the server-side copy and sent as plain draws. */
	@Override
	public void drawIndexedIndirect(GpuBufferSlice commands, int drawCount) {
		this.prepare(true);
		Storage storage = ((RemoteBuffer) commands.buffer()).storage;
		this.stream.begin(Op.DRAW_INDEXED).mem(storage.address + commands.offset(), drawCount * 20).end();
	}

	@Override
	public void drawIndirect(GpuBufferSlice commands, int drawCount) {
		this.prepare(false);
		Storage storage = ((RemoteBuffer) commands.buffer()).storage;
		this.stream.begin(Op.DRAW).mem(storage.address + commands.offset(), drawCount * 16).end();
	}

	@Override
	public void multiDrawIndexed(IntBuffer parameters, int instanceCount, int firstInstance, int drawCount) {
		throw new UnsupportedOperationException("multiDrawDirectInterleaved is not offered");
	}

	@Override
	public void multiDraw(IntBuffer parameters, int instanceCount, int firstInstance, int drawCount) {
		throw new UnsupportedOperationException("multiDrawDirectInterleaved is not offered");
	}

	@Override
	public void writeTimestamp(GpuQueryPool pool, int index) {
	}
}
