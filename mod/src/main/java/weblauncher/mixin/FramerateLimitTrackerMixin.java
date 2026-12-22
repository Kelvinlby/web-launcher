package weblauncher.mixin;

import com.mojang.blaze3d.platform.FramerateLimitTracker;
import net.minecraft.client.Minecraft;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import weblauncher.render.Input;

/** With nobody watching, a few frames keep the picture current; every frame runs the ticks that are due. */
@Mixin(FramerateLimitTracker.class)
public class FramerateLimitTrackerMixin {
	@Shadow
	@Final
	private Minecraft minecraft;

	@Inject(method = "getFramerateLimit", at = @At("RETURN"), cancellable = true)
	private void weblauncher$slowWhenAlone(CallbackInfoReturnable<Integer> cir) {
		// Loading does part of its work between frames, so it keeps its pace.
		if (Input.isDetached() && this.minecraft.gui.overlay() == null) cir.setReturnValue(Math.min(cir.getReturnValue(), 10));
	}
}
