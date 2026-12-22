package weblauncher.render;

import java.io.IOException;
import java.net.StandardProtocolFamily;
import java.net.UnixDomainSocketAddress;
import java.nio.ByteBuffer;
import java.nio.channels.SocketChannel;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.concurrent.ArrayBlockingQueue;
import org.lwjgl.system.MemoryUtil;

/**
 * Render-thread writer of the command stream. Records collect in one native chunk; a writer thread sends full chunks to
 * the daemon. Two chunks may wait, after which the render thread blocks: that is the frame pacing.
 */
public final class Stream {
	private static final int FLUSH_AT = 4 << 20;
	private final ArrayBlockingQueue<ByteBuffer> full = new ArrayBlockingQueue<>(2);
	private final ArrayBlockingQueue<ByteBuffer> free = new ArrayBlockingQueue<>(4);
	private final SocketChannel channel;
	private final Thread owner = Thread.currentThread();
	private ByteBuffer out = MemoryUtil.memAlloc(FLUSH_AT * 2);
	private int recordStart;
	private long blockedNs;
	private volatile boolean broken;

	Stream(Path socket) throws IOException {
		this.channel = SocketChannel.open(StandardProtocolFamily.UNIX);
		this.channel.connect(UnixDomainSocketAddress.of(socket));
		for (int i = 0; i < 3; i++) this.free.add(MemoryUtil.memAlloc(FLUSH_AT * 2));
		Thread.ofPlatform().daemon().name("weblauncher-stream").start(this::writeLoop);
		Thread.ofPlatform().daemon().name("weblauncher-input").start(() -> Input.listen(this.channel));
	}

	private void writeLoop() {
		ByteBuffer length = MemoryUtil.memAlloc(4);
		try {
			while (true) {
				ByteBuffer chunk = this.full.take();
				if (!this.broken) {
					try {
						length.clear().putInt(chunk.remaining()).flip();
						while (length.hasRemaining()) this.channel.write(length);
						while (chunk.hasRemaining()) this.channel.write(chunk);
					} catch (IOException e) {
						this.broken = true; // the game keeps running with nobody watching
						System.err.println("[weblauncher] daemon gone: " + e);
					}
				}
				chunk.clear();
				this.free.put(chunk);
			}
		} catch (InterruptedException e) {
			Thread.currentThread().interrupt();
		}
	}

	Stream begin(int op) {
		if (Thread.currentThread() != this.owner) throw new IllegalStateException("render command off the render thread");
		this.recordStart = this.out.position();
		return this.i(op).i(0);
	}

	private void need(int bytes) {
		if (this.out.remaining() >= bytes + 8) return;
		this.out = MemoryUtil.memRealloc(this.out, Math.max(this.out.capacity() * 2, this.out.position() + bytes + 8));
		this.out.limit(this.out.capacity());
	}

	Stream i(int v) {
		this.need(4);
		this.out.putInt(v);
		return this;
	}

	Stream f(float v) {
		return this.i(Float.floatToRawIntBits(v));
	}

	Stream d(double v) {
		long bits = Double.doubleToRawLongBits(v);
		return this.i((int) bits).i((int) (bits >>> 32));
	}

	Stream mem(long address, int bytes) {
		this.need(bytes + 4);
		MemoryUtil.memCopy(address, MemoryUtil.memAddress(this.out), bytes);
		this.out.position(this.out.position() + bytes);
		while ((this.out.position() & 3) != 0) this.out.put((byte) 0);
		return this;
	}

	Stream bytes(byte[] data) {
		this.i(data.length);
		this.need(data.length + 4);
		this.out.put(data);
		while ((this.out.position() & 3) != 0) this.out.put((byte) 0);
		return this;
	}

	Stream str(String s) {
		return this.bytes(s.getBytes(StandardCharsets.UTF_8));
	}

	void end() {
		this.out.putInt(this.recordStart + 4, this.out.position() - this.recordStart - 8);
	}

	/** Labels the frames that follow, so the daemon can report each benchmark scene on its own. */
	public void mark(String label) {
		this.begin(Op.MARK).str(label).end();
	}

	void maybeFlush() {
		if (this.out.position() >= FLUSH_AT) this.flush();
	}

	void flush() {
		if (this.out.position() == 0) return;
		long start = System.nanoTime();
		try {
			this.full.put(this.out.flip());
			this.out = this.free.take();
		} catch (InterruptedException e) {
			throw new IllegalStateException(e);
		}
		this.blockedNs += System.nanoTime() - start;
	}

	long takeBlockedNs() {
		long ns = this.blockedNs;
		this.blockedNs = 0;
		return ns;
	}
}
