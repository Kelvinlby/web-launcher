package weblauncher.render;

import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import com.mojang.renderpearl.backend.common.BaseGpuBuffer;
import org.lwjgl.system.MemoryUtil;

/** A buffer as the game sees it. Transient allocations are several of these, with their own usages, over one storage. */
final class RemoteBuffer extends BaseGpuBuffer {
	final Storage storage;
	private final boolean owned;
	private boolean closed;

	/** @param owned whether closing this buffer frees the storage; transient blocks outlive the buffers cut from them */
	RemoteBuffer(int usage, long size, Storage storage, boolean owned) {
		super(usage, size);
		this.storage = storage;
		this.owned = owned;
	}

	@Override
	public boolean isClosed() {
		return this.closed;
	}

	@Override
	public void close() {
		if (this.closed) return;
		this.closed = true;
		if (this.owned) this.storage.free();
	}

	@Override
	public GpuBufferSlice.MappedView map(long offset, long length, boolean read, boolean write) {
		if (this.closed) throw new IllegalStateException("Buffer already closed");
		if (offset < 0 || length < 0 || offset + length > this.size()) throw new IllegalArgumentException("Mapping outside the buffer");
		return this.view(offset, length, write);
	}

	GpuBufferSlice.MappedView view(long offset, long length, boolean write) {
		boolean[] done = new boolean[1];
		return new GpuBufferSlice.MappedView(this.slice(offset, length), MemoryUtil.memByteBuffer(this.storage.address + offset, (int) length), () -> {
			if (done[0]) return;
			done[0] = true;
			if (write) this.storage.dirty(offset, length);
		});
	}
}
