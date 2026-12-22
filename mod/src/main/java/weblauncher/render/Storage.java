package weblauncher.render;

import java.util.Arrays;
import org.lwjgl.system.MemoryUtil;

/**
 * One GPU buffer and its server-side copy. Writes only mark ranges dirty; bytes enter the stream when a draw needs them,
 * so staging buffers, whose contents are copied here instead of in the browser, are never sent.
 */
final class Storage {
	private static final int MERGE_GAP = 32;
	private final Stream stream;
	final int id;
	final long size;
	final long address;
	private boolean announced, freed;
	private long[] starts = new long[8], ends = new long[8];
	private int count;

	Storage(Stream stream, int id, long size) {
		this.stream = stream;
		this.id = id;
		this.size = size + 3 & ~3L;
		this.address = MemoryUtil.nmemCallocChecked(1, Math.max(4, this.size));
	}

	void clearDirty() {
		this.count = 0;
	}

	void dirty(long from, long length) {
		if (length <= 0) return;
		long start = from & ~3L, end = Math.min(this.size, from + length + 3 & ~3L);
		int first = 0;
		while (first < this.count && this.ends[first] + MERGE_GAP < start) first++;
		int last = first;
		while (last < this.count && this.starts[last] <= end + MERGE_GAP) {
			start = Math.min(start, this.starts[last]);
			end = Math.max(end, this.ends[last]);
			last++;
		}
		int removed = last - first;
		if (removed == 0) {
			if (this.count == this.starts.length) {
				this.starts = Arrays.copyOf(this.starts, this.count * 2);
				this.ends = Arrays.copyOf(this.ends, this.count * 2);
			}
			System.arraycopy(this.starts, first, this.starts, first + 1, this.count - first);
			System.arraycopy(this.ends, first, this.ends, first + 1, this.count - first);
			this.count++;
		} else if (removed > 1) {
			System.arraycopy(this.starts, last, this.starts, first + 1, this.count - last);
			System.arraycopy(this.ends, last, this.ends, first + 1, this.count - last);
			this.count -= removed - 1;
		}
		this.starts[first] = start;
		this.ends[first] = end;
	}

	/** Sends the dirty bytes inside [from, from+length), before the draw that reads them. */
	void sync(long from, long length, int usage) {
		if (!this.announced) {
			this.announced = true;
			this.stream.begin(Op.BUF_CREATE).i(this.id).i((int) this.size).end();
		}
		long to = Math.min(this.size, from + length + 3 & ~3L);
		from &= ~3L;
		for (int i = 0; i < this.count; ) {
			long start = Math.max(from, this.starts[i]), end = Math.min(to, this.ends[i]);
			if (start >= end) {
				i++;
				continue;
			}
			this.stream.begin(Op.BUF_DATA).i(this.id).i((int) start).i(usage).mem(this.address + start, (int) (end - start)).end();
			long oldStart = this.starts[i], oldEnd = this.ends[i];
			System.arraycopy(this.starts, i + 1, this.starts, i, this.count - i - 1);
			System.arraycopy(this.ends, i + 1, this.ends, i, this.count - i - 1);
			this.count--;
			if (oldStart < start) i = this.insert(i, oldStart, start);
			if (end < oldEnd) i = this.insert(i, end, oldEnd);
		}
	}

	private int insert(int at, long start, long end) {
		if (this.count == this.starts.length) {
			this.starts = Arrays.copyOf(this.starts, this.count * 2);
			this.ends = Arrays.copyOf(this.ends, this.count * 2);
		}
		System.arraycopy(this.starts, at, this.starts, at + 1, this.count - at);
		System.arraycopy(this.ends, at, this.ends, at + 1, this.count - at);
		this.starts[at] = start;
		this.ends[at] = end;
		this.count++;
		return at + 1;
	}

	void free() {
		if (this.freed) return;
		this.freed = true;
		if (this.announced) this.stream.begin(Op.BUF_DESTROY).i(this.id).end();
		MemoryUtil.nmemFree(this.address);
	}
}
