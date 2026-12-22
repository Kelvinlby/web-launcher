package weblauncher.render;

import com.mojang.renderpearl.api.device.BackendCreationException;
import com.mojang.renderpearl.api.device.GpuBackend;
import com.mojang.renderpearl.api.device.GpuDebugOptions;
import com.mojang.renderpearl.api.device.GpuDevice;
import com.mojang.renderpearl.frontend.FrontendGpuDevice;
import java.io.IOException;
import java.nio.file.Path;
import org.lwjgl.sdl.SDLVideo;

public final class RemoteBackend implements GpuBackend {
	@Override
	public String getName() {
		return "Web Launcher";
	}

	@Override
	public void loadLibrary() {
	}

	@Override
	public void unloadLibrary() {
	}

	@Override
	public long createWindow(String title, int width, int height, long flags) {
		return SDLVideo.SDL_CreateWindow(title, width, height, flags);
	}

	@Override
	public GpuDevice createDevice(GpuDebugOptions options) throws BackendCreationException {
		String socket = System.getProperty("weblauncher.socket", "/tmp/weblauncher.sock");
		try {
			return new FrontendGpuDevice(new RemoteDevice(new Stream(Path.of(socket))));
		} catch (IOException e) {
			throw new BackendCreationException("No daemon at " + socket + ": " + e, BackendCreationException.Reason.OTHER);
		}
	}
}
