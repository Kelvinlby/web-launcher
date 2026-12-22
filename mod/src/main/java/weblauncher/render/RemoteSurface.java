package weblauncher.render;

import com.mojang.renderpearl.api.device.GpuSurface;
import com.mojang.renderpearl.api.textures.GpuTextureView;
import com.mojang.renderpearl.backend.api.CommandEncoderBackend;
import com.mojang.renderpearl.backend.api.GpuSurfaceBackend;
import java.lang.management.ManagementFactory;
import java.lang.management.ThreadMXBean;
import java.util.Collection;
import java.util.EnumSet;

final class RemoteSurface implements GpuSurfaceBackend {
	private static final ThreadMXBean THREADS = ManagementFactory.getThreadMXBean();
	private final Stream stream;
	private int view;
	private long lastCpu = THREADS.getCurrentThreadCpuTime(), lastWall = System.nanoTime();

	RemoteSurface(RemoteDevice device) {
		this.stream = device.stream;
	}

	@Override
	public void configure(GpuSurface.Configuration config) {
	}

	@Override
	public boolean isSuboptimal() {
		return false;
	}

	@Override
	public void acquireNextTexture() {
	}

	@Override
	public void blitFromTexture(CommandEncoderBackend encoder, GpuTextureView view) {
		this.view = ((RemoteDevice.View) view).id;
		this.stream.begin(Op.PRESENT).i(this.view).end();
	}

	/** Closes the frame with what it cost the render thread: CPU time, wall time and time blocked on the daemon, in microseconds. */
	@Override
	public void present() {
		long cpu = THREADS.getCurrentThreadCpuTime(), wall = System.nanoTime();
		Input.describeCamera(this.stream);
		this.stream.begin(Op.FRAME_STATS).i((int) ((cpu - this.lastCpu) / 1000)).i((int) ((wall - this.lastWall) / 1000))
			.i((int) (this.stream.takeBlockedNs() / 1000)).end();
		this.lastCpu = cpu;
		this.lastWall = wall;
		this.stream.flush();
	}

	@Override
	public Collection<GpuSurface.PresentMode> supportedPresentModes() {
		return EnumSet.of(GpuSurface.PresentMode.FIFO, GpuSurface.PresentMode.IMMEDIATE);
	}

	@Override
	public void close() {
	}
}
