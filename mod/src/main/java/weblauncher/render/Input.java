package weblauncher.render;

import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import java.io.EOFException;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.channels.SocketChannel;
import java.nio.charset.StandardCharsets;
import java.util.BitSet;
import java.util.concurrent.ConcurrentLinkedQueue;
import net.minecraft.client.Camera;
import net.minecraft.client.Minecraft;
import net.minecraft.client.input.KeyEvent;
import net.minecraft.client.input.MouseButtonInfo;
import org.joml.Matrix4f;

/** The browser's mouse and keyboard, and what it needs to turn the view on its own until the game catches up. */
public final class Input {
	private static final int MOVE = 1, BUTTON = 2, WHEEL = 3, KEY = 4, TEXT = 5, RELEASE_ALL = 6, DETACHED = 7;
	private static final ConcurrentLinkedQueue<ByteBuffer> QUEUE = new ConcurrentLinkedQueue<>();
	private static final BitSet KEYS = new BitSet(512), BUTTONS = new BitSet(8);
	private static double movedX, movedY; // all mouse movement received so far, in the browser's pixels
	private static int worldProjection;
	private static volatile boolean detached = true;

	private Input() {
	}

	/** Reads {u32 type, u32 bytes, payload} messages until the daemon goes away. */
	static void listen(SocketChannel channel) {
		ByteBuffer head = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN);
		try {
			while (true) {
				fill(channel, head.clear());
				int type = head.getInt(), length = head.getInt();
				if (length < 0 || length > 1 << 20) throw new IOException("bad message length " + length);
				if (type == DETACHED) {
					fill(channel, head.clear().limit(4));
					detached = head.getInt() != 0;
					continue;
				}
				ByteBuffer message = ByteBuffer.allocate(4 + length).order(ByteOrder.LITTLE_ENDIAN).putInt(type);
				while (message.hasRemaining()) if (channel.read(message) < 0) throw new EOFException();
				QUEUE.add(message.flip());
			}
		} catch (IOException e) {
			QUEUE.add(ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(0, RELEASE_ALL));
		}
	}

	private static void fill(SocketChannel channel, ByteBuffer buffer) throws IOException {
		while (buffer.hasRemaining()) if (channel.read(buffer) < 0) throw new EOFException();
		buffer.flip();
	}

	/** Hands everything received to the game, right before it turns the player for the next frame. */
	public static void apply(Minecraft mc) {
		long window = mc.getWindow().handle();
		for (ByteBuffer m; (m = QUEUE.poll()) != null; ) {
			switch (m.getInt()) {
				case MOVE -> {
					float x = m.getFloat(), y = m.getFloat(), dx = m.getFloat(), dy = m.getFloat();
					movedX += dx;
					movedY += dy;
					mc.mouseHandler.onMove(window, x, y, dx, dy);
				}
				case BUTTON -> button(mc, m.getInt(), m.getInt() != 0);
				case WHEEL -> mc.mouseHandler.onScroll(window, m.getFloat(), m.getFloat());
				case KEY -> {
					int key = m.getInt(), keycode = m.getInt(), modifiers = m.getInt(), action = m.getInt();
					if (key < 0 || key >= 512) continue;
					KEYS.set(key, action != 0);
					mc.keyboardHandler.keyPress(window, action, new KeyEvent(key, keycode, modifiers));
				}
				case TEXT -> mc.keyboardHandler.textInput(window, StandardCharsets.UTF_8.decode(m).toString());
				case RELEASE_ALL -> {
					for (int key = KEYS.nextSetBit(0); key >= 0; key = KEYS.nextSetBit(key + 1)) mc.keyboardHandler.keyPress(window, 0, new KeyEvent(key, 0, 0));
					KEYS.clear();
					for (int b = BUTTONS.nextSetBit(0); b >= 0; b = BUTTONS.nextSetBit(b + 1)) button(mc, b, false);
				}
				default -> {
				}
			}
		}
	}

	private static void button(Minecraft mc, int button, boolean pressed) {
		if (button < 0 || button > 7) return;
		BUTTONS.set(button, pressed);
		int modifiers = (KEYS.get(225) ? 1 : 0) | (KEYS.get(229) ? 2 : 0) | (KEYS.get(224) ? 64 : 0) | (KEYS.get(228) ? 128 : 0) | (KEYS.get(226) ? 256 : 0) | (KEYS.get(230) ? 512 : 0);
		mc.mouseHandler.onButton(mc.getWindow().handle(), new MouseButtonInfo(button, modifiers), pressed ? 1 : 0);
	}

	/** Whether no browser is watching. The game then draws little, and does not pause. */
	public static boolean isDetached() {
		return detached;
	}

	public static boolean isKeyDown(int key) {
		return key >= 0 && KEYS.get(key);
	}

	/** Notes the buffer holding the world's projection; the hand and the interface have their own. */
	public static void worldProjection(GpuBufferSlice slice) {
		worldProjection = ((RemoteBuffer) slice.buffer()).storage.id;
	}

	/** Says how the frame just drawn was looked at, and which mouse movement that already includes. */
	static void describeCamera(Stream stream) {
		Minecraft mc = Minecraft.getInstance();
		if (mc == null || mc.mouseHandler == null || mc.gameRenderer == null) return;
		Camera camera = mc.gameRenderer.mainCamera();
		boolean grabbed = mc.mouseHandler.isMouseGrabbed(), still = mc.player == null || mc.options.smoothCamera || mc.player.isScoping() || !mc.options.getCameraType().isFirstPerson();
		double s = mc.options.sensitivity().get() * 0.6F + 0.2F, degrees = grabbed && !still ? s * s * s * 8 * 0.15 : 0;
		Matrix4f view = camera.getViewRotationMatrix(new Matrix4f());
		stream.begin(Op.CAMERA).i(grabbed ? 1 : 0).i(worldProjection).f((float) (mc.options.invertMouseX().get() ? -degrees : degrees)).f((float) (mc.options.invertMouseY().get() ? -degrees : degrees))
			.f(camera.yRot()).f(camera.xRot()).d(movedX).d(movedY)
			.f(view.m00()).f(view.m01()).f(view.m02()).f(view.m10()).f(view.m11()).f(view.m12()).f(view.m20()).f(view.m21()).f(view.m22()).end();
	}
}
