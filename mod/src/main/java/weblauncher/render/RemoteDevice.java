package weblauncher.render;

import com.mojang.renderpearl.api.GpuFormat;
import com.mojang.renderpearl.api.buffers.GpuBuffer;
import com.mojang.renderpearl.api.commands.GpuQueryPool;
import com.mojang.renderpearl.api.device.DeviceFeatures;
import com.mojang.renderpearl.api.device.DeviceInfo;
import com.mojang.renderpearl.api.device.DeviceLimits;
import com.mojang.renderpearl.api.device.DeviceType;
import com.mojang.renderpearl.api.device.HintsAndWorkarounds;
import com.mojang.renderpearl.api.pipeline.BindGroupLayout;
import com.mojang.renderpearl.api.pipeline.BlendEquation;
import com.mojang.renderpearl.api.pipeline.ColorTargetState;
import com.mojang.renderpearl.api.pipeline.DepthStencilState;
import com.mojang.renderpearl.api.textures.AddressMode;
import com.mojang.renderpearl.api.textures.FilterMode;
import com.mojang.renderpearl.api.textures.GpuSampler;
import com.mojang.renderpearl.api.textures.GpuTexture;
import com.mojang.renderpearl.api.textures.GpuTextureView;
import com.mojang.renderpearl.backend.api.BackendRenderPipeline;
import com.mojang.renderpearl.backend.api.CommandEncoderBackend;
import com.mojang.renderpearl.backend.api.GpuDeviceBackend;
import com.mojang.renderpearl.backend.api.GpuSurfaceBackend;
import com.mojang.renderpearl.backend.common.BaseGpuTexture;
import com.mojang.renderpearl.backend.common.BaseGpuTextureView;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.List;
import java.util.OptionalDouble;
import java.util.OptionalLong;
import java.util.Set;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;
import java.util.function.Supplier;
import org.jspecify.annotations.Nullable;
import org.lwjgl.system.MemoryUtil;

public final class RemoteDevice implements GpuDeviceBackend {
	private static @Nullable RemoteDevice instance;

	final Stream stream;
	private final AtomicInteger ids = new AtomicInteger(1);
	private final RemoteCommandEncoder encoder;
	// The limits every WebGPU browser guarantees, except the draw-indirect count: indirect draws are expanded here.
	private final DeviceInfo info = new DeviceInfo("Browser WebGPU", "Web Launcher", "stream 1", true, "Web Launcher", 1.0F,
		new DeviceLimits(16, 256, 8192, 256L << 20, 0, 8, Integer.MAX_VALUE),
		new DeviceFeatures(false, false, false, true, true, true, true, false),
		Set.of(), new HintsAndWorkarounds(false, false, false, false), DeviceType.OTHER);

	RemoteDevice(Stream stream) {
		this.stream = stream;
		this.encoder = new RemoteCommandEncoder(this);
		instance = this;
	}

	public static @Nullable Stream currentStream() {
		return instance == null ? null : instance.stream;
	}

	int nextId() {
		return this.ids.getAndIncrement();
	}

	Storage newStorage(long size) {
		return new Storage(this.stream, this.nextId(), size);
	}

	@Override
	public GpuSurfaceBackend createSurface(long window, BooleanSupplier iconified) {
		return new RemoteSurface(this);
	}

	@Override
	public CommandEncoderBackend createCommandEncoder() {
		return this.encoder;
	}

	static final class Sampler implements GpuSampler {
		final int id;
		private final Stream stream;
		private final AddressMode u, v;
		private final FilterMode min, mag;
		private final int anisotropy;
		private final OptionalDouble maxLod;
		private boolean closed;

		Sampler(RemoteDevice device, AddressMode u, AddressMode v, FilterMode min, FilterMode mag, int anisotropy, OptionalDouble maxLod) {
			this.id = device.nextId();
			this.stream = device.stream;
			this.u = u;
			this.v = v;
			this.min = min;
			this.mag = mag;
			this.anisotropy = anisotropy;
			this.maxLod = maxLod;
			this.stream.begin(Op.SAMPLER_CREATE).i(this.id).i(u.ordinal()).i(v.ordinal()).i(min.ordinal()).i(mag.ordinal()).i(anisotropy)
				.f((float) maxLod.orElse(1000.0)).end();
		}

		@Override
		public AddressMode getAddressModeU() {
			return this.u;
		}

		@Override
		public AddressMode getAddressModeV() {
			return this.v;
		}

		@Override
		public FilterMode getMinFilter() {
			return this.min;
		}

		@Override
		public FilterMode getMagFilter() {
			return this.mag;
		}

		@Override
		public int getMaxAnisotropy() {
			return this.anisotropy;
		}

		@Override
		public OptionalDouble getMaxLod() {
			return this.maxLod;
		}

		@Override
		public boolean isClosed() {
			return this.closed;
		}

		@Override
		public void close() {
			if (this.closed) return;
			this.closed = true;
			this.stream.begin(Op.SAMPLER_DESTROY).i(this.id).end();
		}
	}

	static final class Texture extends BaseGpuTexture {
		final int id;
		private final Stream stream;
		private boolean closed;
		private int views;

		Texture(RemoteDevice device, int usage, String label, GpuFormat format, int width, int height, int layers, int mips) {
			super(usage, label, format, width, height, layers, mips);
			this.id = device.nextId();
			this.stream = device.stream;
			this.stream.begin(Op.TEX_CREATE).i(this.id).i(usage).i(width).i(height).i(layers).i(mips).str(format.name()).str(label).end();
		}

		private void release() {
			if (this.closed && this.views == 0) this.stream.begin(Op.TEX_DESTROY).i(this.id).end();
		}

		@Override
		public boolean isClosed() {
			return this.closed;
		}

		@Override
		public void close() {
			if (this.closed) return;
			this.closed = true;
			this.release();
		}
	}

	static final class View extends BaseGpuTextureView {
		final int id;
		private final Texture texture;
		private boolean closed;

		View(RemoteDevice device, Texture texture, int baseMip, int mips) {
			super(texture, baseMip, mips);
			this.texture = texture;
			this.id = device.nextId();
			texture.views++;
			texture.stream.begin(Op.VIEW_CREATE).i(this.id).i(texture.id).i(baseMip).i(mips).end();
		}

		@Override
		public boolean isClosed() {
			return this.closed;
		}

		@Override
		public void close() {
			if (this.closed) return;
			this.closed = true;
			this.texture.stream.begin(Op.VIEW_DESTROY).i(this.id).end();
			this.texture.views--;
			this.texture.release();
		}
	}

	@Override
	public GpuSampler createSampler(AddressMode u, AddressMode v, FilterMode min, FilterMode mag, int anisotropy, OptionalDouble maxLod) {
		return new Sampler(this, u, v, min, mag, anisotropy, maxLod);
	}

	@Override
	public GpuTexture createTexture(@Nullable String label, int usage, GpuFormat format, int width, int height, int layers, int mips) {
		return new Texture(this, usage, label == null ? "unnamed" : label, format, width, height, layers, mips);
	}

	@Override
	public GpuTextureView createTextureView(GpuTexture texture, int baseMip, int mips) {
		return new View(this, (Texture) texture, baseMip, mips);
	}

	@Override
	public GpuBuffer createBuffer(@Nullable Supplier<String> label, int usage, long size) {
		return new RemoteBuffer(usage, size, this.newStorage(size), true);
	}

	@Override
	public GpuBuffer createBuffer(@Nullable Supplier<String> label, int usage, ByteBuffer data) {
		int size = data.remaining();
		RemoteBuffer buffer = new RemoteBuffer(usage, size, this.newStorage(size), true);
		MemoryUtil.memCopy(MemoryUtil.memAddress(data), buffer.storage.address, size);
		buffer.storage.dirty(0, size);
		return buffer;
	}

	static final class Pipeline implements BackendRenderPipeline {
		final int id;
		final int uniforms;
		private final Stream stream;
		private boolean closed;

		Pipeline(RemoteDevice device, int uniforms, String json, List<byte[]> spirv) {
			this.id = device.nextId();
			this.uniforms = uniforms;
			this.stream = device.stream;
			this.stream.begin(Op.PIPE_CREATE).i(this.id).str(json).i(spirv.size());
			for (byte[] module : spirv) this.stream.bytes(module);
			this.stream.end();
		}

		@Override
		public boolean isClosed() {
			return this.closed;
		}

		@Override
		public void close() {
			if (this.closed) return;
			this.closed = true;
			this.stream.begin(Op.PIPE_DESTROY).i(this.id).end();
		}
	}

	/** May run off the render thread: everything is copied out of the request, and only finishCompile writes the stream. */
	@Override
	public BackendRenderPipeline.Pending compilePipeline(BackendRenderPipeline.CreateInfo info) {
		List<byte[]> spirv = new ArrayList<>();
		for (var shader : info.shaders()) {
			ByteBuffer code = shader.module().spv().duplicate();
			byte[] bytes = new byte[code.remaining()];
			code.get(bytes);
			spirv.add(bytes);
		}
		String json = describe(info);
		int uniforms = info.uniforms().size();
		return () -> new Pipeline(this, uniforms, json, spirv);
	}

	private static String describe(BackendRenderPipeline.CreateInfo info) {
		StringBuilder s = new StringBuilder("{\"name\":").append(quote(info.name())).append(",\"stages\":[");
		join(s, info.shaders(), shader -> "{\"type\":\"" + shader.module().type().name() + "\",\"name\":" + quote(shader.name()) + "}");
		s.append("],\"vertexBuffers\":[");
		join(s, info.vertexBuffers(), b -> "{\"slot\":" + b.bufferSlot() + ",\"stride\":" + b.stride() + ",\"stepRate\":" + b.stepRate() + "}");
		s.append("],\"attributes\":[");
		join(s, info.attribBindings(), a -> "{\"slot\":" + a.bufferSlot() + ",\"location\":" + a.location() + ",\"offset\":" + a.offset() + ",\"format\":\"" + a.format() + "\"}");
		s.append("],\"uniforms\":[");
		join(s, info.uniforms(), u -> "{\"name\":" + quote(u.name()) + ",\"type\":\"" + u.type() + "\",\"format\":" + (u.gpuFormat() == null ? "null" : "\"" + u.gpuFormat() + "\"") + "}");
		s.append("],\"targets\":[");
		join(s, info.colorTargetStates(), RemoteDevice::target);
		DepthStencilState depth = info.depthStencilState();
		s.append("],\"depth\":").append(depth == null ? "null" : "{\"compare\":\"" + depth.depthTest() + "\",\"write\":" + depth.writeDepth()
			+ ",\"biasSlope\":" + depth.depthBiasScaleFactor() + ",\"bias\":" + depth.depthBiasConstant() + "}");
		// The sprite shaders carry an animation's progress in the upper bits of the vertex index. Knowing that they do not
		// move anything lets the daemon see that a later frame of a sprite replaces an earlier one.
		if (info.name().contains("animate_sprite")) s.append(",\"indexMask\":7");
		return s.append(",\"push\":").append(info.pushConstantsSize()).append(",\"cull\":").append(info.cull())
			.append(",\"polygon\":\"").append(info.polygonMode()).append("\",\"topology\":\"").append(info.primitiveTopology()).append("\"}").toString();
	}

	private static String target(@Nullable ColorTargetState state) {
		if (state == null) return "null";
		String blend = state.blendFunction().map(b -> "{\"color\":" + equation(b.color()) + ",\"alpha\":" + equation(b.alpha()) + "}").orElse("null");
		return "{\"format\":\"" + state.format() + "\",\"mask\":" + state.writeMask() + ",\"blend\":" + blend + "}";
	}

	private static String equation(BlendEquation e) {
		return "{\"src\":\"" + e.sourceFactor() + "\",\"dst\":\"" + e.destFactor() + "\",\"op\":\"" + e.op() + "\"}";
	}

	private static <T> void join(StringBuilder s, List<T> items, java.util.function.Function<T, String> each) {
		for (int i = 0; i < items.size(); i++) s.append(i == 0 ? "" : ",").append(each.apply(items.get(i)));
	}

	private static String quote(String text) {
		return "\"" + text.replace("\\", "\\\\").replace("\"", "\\\"") + "\"";
	}

	@Override
	public List<String> getLastDebugMessages() {
		return List.of();
	}

	@Override
	public boolean isDebuggingEnabled() {
		return false;
	}

	@Override
	public void close() {
		this.stream.flush();
	}

	@Override
	public GpuQueryPool createTimestampQueryPool(int size) {
		return new GpuQueryPool() {
			@Override
			public int size() {
				return size;
			}

			@Override
			public OptionalLong getValue(int index) {
				return OptionalLong.of(0);
			}

			@Override
			public OptionalLong[] getValues(int index, int count) {
				OptionalLong[] values = new OptionalLong[count];
				java.util.Arrays.fill(values, OptionalLong.of(0));
				return values;
			}

			@Override
			public void close() {
			}
		};
	}

	@Override
	public long getTimestampCalibrationOffset() {
		return 0;
	}

	@Override
	public DeviceInfo getDeviceInfo() {
		return this.info;
	}
}
