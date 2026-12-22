package weblauncher.render;

import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import com.mojang.renderpearl.api.buffers.TransientMemory;
import com.mojang.renderpearl.backend.util.TransientBlockAllocator;
import com.mojang.renderpearl.backend.util.TransientBlockAllocator.Allocator;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.List;
import org.lwjgl.system.MemoryUtil;

/** Per-frame scratch memory, on the same block allocator the game's own backends use. */
final class RemoteTransientMemory implements TransientMemory {
	private static final long BLOCK = 512 << 10;

	private record GpuBlock(Storage storage) implements Allocator.Block {
		@Override
		public boolean suboptimal() {
			return false;
		}
	}

	private final TransientBlockAllocator<Allocator.CpuBlock> cpu = new TransientBlockAllocator<>(BLOCK, 16, Allocator.CpuBlock.memalloc());
	private final TransientBlockAllocator<GpuBlock> gpu;

	RemoteTransientMemory(RemoteDevice device) {
		this.gpu = new TransientBlockAllocator<>(BLOCK, 1L << 62,
			Allocator.create(size -> new GpuBlock(device.newStorage(size)), block -> block.storage.free()), block -> block.storage.clearDirty());
	}

	void rotate() {
		this.cpu.rotate().run();
		this.gpu.rotate().run();
	}

	@Override
	public ByteBuffer allocateCpu(long size, long alignment, long minimum, long element) {
		var a = this.cpu.allocate(size, alignment, minimum, element);
		return MemoryUtil.memByteBuffer(a.block().address() + a.offset(), (int) a.size());
	}

	@Override
	public GpuBufferSlice allocateGpu(long size, long alignment, int usage, long minimum, long element) {
		var a = this.gpu.allocate(size, Math.max(4, alignment), minimum, element);
		Storage storage = a.block().storage;
		return new RemoteBuffer(usage, storage.size, storage, false).slice(a.offset(), a.size());
	}

	@Override
	public GpuBufferSlice.MappedView allocateGpuMapped(long size, long alignment, int usage, long minimum, long element) {
		GpuBufferSlice slice = this.allocateGpu(size, alignment, usage, minimum, element);
		return ((RemoteBuffer) slice.buffer()).view(slice.offset(), slice.length(), true);
	}

	@Override
	public GpuBufferSlice.MappedView allocateStaging(long size, long alignment, int usage, long minimum, long element) {
		return this.allocateGpuMapped(size, alignment, usage, minimum, element);
	}

	@Override
	public GpuBufferSlice uploadGpu(List<ByteBuffer> data, long alignment, int usage, long minimum, long element) {
		long total = 0;
		for (ByteBuffer part : data) total = align(total + part.remaining(), alignment);
		GpuBufferSlice slice = this.allocateGpu(total, alignment, usage);
		Storage storage = ((RemoteBuffer) slice.buffer()).storage;
		long at = slice.offset();
		for (ByteBuffer part : data) {
			MemoryUtil.memCopy(MemoryUtil.memAddress(part), storage.address + at, part.remaining());
			at = align(at + part.remaining(), alignment);
		}
		storage.dirty(slice.offset(), total);
		return slice;
	}

	private static long align(long value, long alignment) {
		return (value + alignment - 1) / alignment * alignment;
	}

	@Override
	public GpuBufferSlice uploadStaging(List<ByteBuffer> data, long alignment, int usage, long minimum, long element) {
		return this.uploadGpu(data, alignment, usage, minimum, element);
	}

	@Override
	public List<GpuBufferSlice> multiUploadGpu(List<ByteBuffer> data, long alignment, int usage) {
		List<GpuBufferSlice> slices = new ArrayList<>(data.size());
		for (ByteBuffer part : data) slices.add(this.uploadGpu(part, alignment, usage));
		return slices;
	}

	@Override
	public List<GpuBufferSlice> multiUploadStaging(List<ByteBuffer> data, long alignment, int usage) {
		return this.multiUploadGpu(data, alignment, usage);
	}
}
