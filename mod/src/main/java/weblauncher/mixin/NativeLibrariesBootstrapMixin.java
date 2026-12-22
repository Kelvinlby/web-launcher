package weblauncher.mixin;

import com.mojang.blaze3d.platform.NativeLibrariesBootstrap;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** The game refuses to start where libGL is not installed, as on most servers. Nothing here ever calls it. */
@Mixin(NativeLibrariesBootstrap.class)
public class NativeLibrariesBootstrapMixin {
	@Inject(method = "loadOpenGL", at = @At("HEAD"), cancellable = true)
	private static void weblauncher$noOpenGL(CallbackInfo ci) {
		ci.cancel();
	}
}
