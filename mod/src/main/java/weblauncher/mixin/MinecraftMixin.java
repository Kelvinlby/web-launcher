package weblauncher.mixin;

import net.minecraft.client.Minecraft;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import weblauncher.bench.Bench;

@Mixin(Minecraft.class)
public class MinecraftMixin {
	@Inject(method = "tick", at = @At("TAIL"))
	private void weblauncher$tick(CallbackInfo ci) {
		Bench.tick((Minecraft) (Object) this);
	}

	/** The dummy window never has focus; the game would ignore the mouse. */
	@Inject(method = "isWindowActive", at = @At("HEAD"), cancellable = true)
	private void weblauncher$active(CallbackInfoReturnable<Boolean> cir) {
		cir.setReturnValue(true);
	}

	/** A detached browser must never pause a singleplayer world. */
	@Inject(method = "pauseIfInactive", at = @At("HEAD"), cancellable = true)
	private void weblauncher$neverPause(CallbackInfo ci) {
		ci.cancel();
	}
}
