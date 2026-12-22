package weblauncher.mixin;

import net.minecraft.client.Minecraft;
import net.minecraft.client.MouseHandler;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import weblauncher.render.Input;

@Mixin(MouseHandler.class)
public class MouseHandlerMixin {
	@Shadow
	private boolean ignoreFirstMove;
	@Shadow
	private boolean mouseGrabbed;

	/** The first movement after a grab is a jump on a real desktop. From the browser it is real, and already on screen there. */
	@Inject(method = "onMove", at = @At("HEAD"))
	private void weblauncher$useFirstMove(CallbackInfo ci) {
		if (this.mouseGrabbed) this.ignoreFirstMove = false;
	}

	@Inject(method = "handleAccumulatedMovement", at = @At("HEAD"))
	private void weblauncher$input(CallbackInfo ci) {
		Input.apply(Minecraft.getInstance());
	}

	/** The pointer is the browser's; the dummy window's position means nothing. */
	@Inject(method = "resyncMousePosition", at = @At("HEAD"), cancellable = true)
	private void weblauncher$noResync(CallbackInfo ci) {
		ci.cancel();
	}
}
