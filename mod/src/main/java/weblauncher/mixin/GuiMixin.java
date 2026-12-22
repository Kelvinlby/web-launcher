package weblauncher.mixin;

import net.minecraft.client.gui.Gui;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import weblauncher.render.Input;

/** A menu left open must not stop a singleplayer world once the browser is closed. */
@Mixin(Gui.class)
public class GuiMixin {
	@Inject(method = "isPausing", at = @At("HEAD"), cancellable = true)
	private void weblauncher$runWhenAlone(CallbackInfoReturnable<Boolean> cir) {
		if (Input.isDetached()) cir.setReturnValue(false);
	}
}
