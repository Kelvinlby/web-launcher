package weblauncher.mixin;

import com.mojang.renderpearl.api.device.GpuBackend;
import net.minecraft.client.PreferredGraphicsApi;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import weblauncher.render.RemoteBackend;

/** The only backend the game may use is the remote one: a server has no GPU to fall back to. */
@Mixin(PreferredGraphicsApi.class)
public class PreferredGraphicsApiMixin {
	@Inject(method = "getBackendsToTry", at = @At("HEAD"), cancellable = true)
	private void weblauncher$remoteOnly(CallbackInfoReturnable<GpuBackend[]> cir) {
		cir.setReturnValue(new GpuBackend[]{new RemoteBackend()});
	}
}
