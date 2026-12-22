package weblauncher.render;

import com.mojang.blaze3d.systems.RenderSystem;
import com.mojang.renderpearl.api.buffers.GpuBuffer;
import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import com.mojang.renderpearl.api.buffers.TransientMemory;
import com.mojang.renderpearl.api.commands.GpuFence;
import com.mojang.renderpearl.api.commands.GpuQueryPool;
import com.mojang.renderpearl.api.commands.RenderPassDescriptor;
import com.mojang.renderpearl.api.textures.GpuTexture;
import com.mojang.renderpearl.backend.api.CommandEncoderBackend;
import com.mojang.renderpearl.backend.api.RenderPassBackend;
import java.nio.ByteBuffer;
import org.joml.Vector4fc;
import org.lwjgl.system.MemoryUtil;

final class RemoteCommandEncoder implements CommandEncoderBackend {
	private final Stream stream;
	private final RemoteTransientMemory transientMemory;
	private long submits;

	RemoteCommandEncoder(RemoteDevice device) {
		this.stream = device.stream;
		this.transientMemory = new RemoteTransientMemory(device);
	}

	@Override
	public void submit() {
		this.submits++;
		this.transientMemory.rotate();
		this.stream.maybeFlush();
	}

	@Override
	public TransientMemory transientMemory() {
		return this.transientMemory;
	}

	private void color(Vector4fc c) {
		this.stream.f(c.x()).f(c.y()).f(c.z()).f(c.w());
	}

	@Override
	public RenderPassBackend createRenderPass(RenderPassDescriptor descriptor) {
		var area = descriptor.renderArea();
		var colors = descriptor.colorAttachments();
		this.stream.begin(Op.PASS_BEGIN).str(descriptor.label().get()).i(area.x()).i(area.y()).i(area.width()).i(area.height()).i(colors.size());
		for (var attachment : colors) {
			this.stream.i(attachment == null ? 0 : ((RemoteDevice.View) attachment.textureView()).id);
			boolean clear = attachment != null && attachment.clearValue().isPresent();
			this.stream.i(clear ? 1 : 0);
			if (clear) this.color(attachment.clearValue().get());
			else this.stream.i(0).i(0).i(0).i(0);
		}
		var depth = descriptor.depthAttachment();
		boolean clear = depth != null && depth.clearValue().isPresent();
		this.stream.i(depth == null ? 0 : ((RemoteDevice.View) depth.textureView()).id).i(clear ? 1 : 0)
			.f(clear ? (float) depth.clearValue().getAsDouble() : 0).end();
		return new RemoteRenderPass(this.stream);
	}

	@Override
	public void submitRenderPass() {
		this.stream.begin(Op.PASS_END).end();
	}

	private static int id(GpuTexture texture) {
		return ((RemoteDevice.Texture) texture).id;
	}

	@Override
	public void clearColorTexture(GpuTexture texture, Vector4fc value) {
		this.stream.begin(Op.CLEAR_COLOR).i(id(texture));
		this.color(value);
		this.stream.end();
	}

	@Override
	public void clearDepthTexture(GpuTexture texture, double value) {
		this.stream.begin(Op.CLEAR_DEPTH).i(id(texture)).f((float) value).end();
	}

	@Override
	public void clearColorAndDepthTextures(GpuTexture color, Vector4fc colorValue, GpuTexture depth, double depthValue) {
		this.clearColorTexture(color, colorValue);
		this.clearDepthTexture(depth, depthValue);
	}

	@Override
	public void clearColorAndDepthTextures(GpuTexture color, Vector4fc colorValue, GpuTexture depth, double depthValue, int x, int y, int width, int height, int mip) {
		this.stream.begin(Op.CLEAR_REGION).i(id(color)).i(id(depth)).i(x).i(y).i(width).i(height).i(mip).f((float) depthValue);
		this.color(colorValue);
		this.stream.end();
	}

	private static Storage storage(GpuBuffer buffer) {
		return ((RemoteBuffer) buffer).storage;
	}

	@Override
	public void writeToBuffer(GpuBufferSlice target, ByteBuffer data) {
		Storage storage = storage(target.buffer());
		int bytes = data.remaining();
		MemoryUtil.memCopy(MemoryUtil.memAddress(data), storage.address + target.offset(), bytes);
		storage.dirty(target.offset(), bytes);
	}

	@Override
	public void copyToBuffer(GpuBufferSlice source, GpuBufferSlice target) {
		Storage from = storage(source.buffer()), to = storage(target.buffer());
		MemoryUtil.memCopy(from.address + source.offset(), to.address + target.offset(), source.length());
		to.dirty(target.offset(), source.length());
	}

	private void upload(GpuTexture target, long rows, long stride, int mip, int layer, int x, int y, int width, int height) {
		int row = width * target.getFormat().blockSize();
		this.stream.begin(Op.TEX_DATA).i(id(target)).i(mip).i(layer).i(x).i(y).i(width).i(height);
		if (stride == row) this.stream.mem(rows, row * height);
		else {
			ByteBuffer packed = this.transientMemory.allocateCpu((long) row * height, 4);
			for (int i = 0; i < height; i++) MemoryUtil.memCopy(rows + i * stride, MemoryUtil.memAddress(packed) + (long) i * row, row);
			this.stream.mem(MemoryUtil.memAddress(packed), row * height);
		}
		this.stream.end();
		this.stream.maybeFlush();
	}

	@Override
	public void writeToTexture(GpuTexture target, ByteBuffer source, int mip, int layer, int x, int y, int width, int height) {
		this.upload(target, MemoryUtil.memAddress(source), (long) width * target.getFormat().blockSize(), mip, layer, x, y, width, height);
	}

	@Override
	public void copyBufferToTexture(GpuBufferSlice source, int sourceX, int sourceY, int sourceWidth, int sourceHeight, GpuTexture target, int x, int y, int width, int height, int mip, int layer) {
		int texel = target.getFormat().blockSize();
		long stride = (long) sourceWidth * texel;
		this.upload(target, storage(source.buffer()).address + source.offset() + sourceY * stride + (long) sourceX * texel, stride, mip, layer, x, y, width, height);
	}

	@Override
	public void copyTextureToBuffer(GpuTexture source, GpuBuffer target, long offset, Runnable callback, int mip) {
		this.copyTextureToBuffer(source, target, offset, callback, mip, 0, 0, source.getWidth(mip), source.getHeight(mip));
	}

	/** Phase 0 has no way back from the browser: readers (screenshots) get zeroes. */
	@Override
	public void copyTextureToBuffer(GpuTexture source, GpuBuffer target, long offset, Runnable callback, int mip, int x, int y, int width, int height) {
		RenderSystem.queueFencedTask(callback);
	}

	@Override
	public void copyTextureToTexture(GpuTexture source, GpuTexture target, int mip, int x, int y, int sourceX, int sourceY, int width, int height) {
		this.stream.begin(Op.TEX_COPY).i(id(source)).i(id(target)).i(mip).i(x).i(y).i(sourceX).i(sourceY).i(width).i(height).end();
	}

	/** Data is copied into the stream at once, so a submit is finished as soon as it is made. */
	@Override
	public GpuFence createFence() {
		long submit = this.submits;
		return new GpuFence() {
			@Override
			public void close() {
			}

			@Override
			public boolean awaitCompletion(long timeoutNs) {
				return RemoteCommandEncoder.this.submits > submit;
			}
		};
	}

	@Override
	public void writeTimestamp(GpuQueryPool pool, int index) {
	}
}
