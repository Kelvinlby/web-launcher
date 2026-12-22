package weblauncher.mixin;

import com.mojang.blaze3d.platform.InputConstants;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import weblauncher.render.Input;

@Mixin(InputConstants.class)
public class InputConstantsMixin {
	@Inject(method = "isKeyDown", at = @At("HEAD"), cancellable = true)
	private static void weblauncher$browserKeys(int key, CallbackInfoReturnable<Boolean> cir) {
		cir.setReturnValue(Input.isKeyDown(key));
	}
}
