package weblauncher.mixin;

import net.minecraft.client.Camera;
import org.joml.Matrix4f;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/** Culls against a wider view than the player's, so turning in the browser uncovers world instead of nothing. */
@Mixin(Camera.class)
public class CameraMixin {
	@Unique
	private static final float MARGIN = Float.parseFloat(System.getProperty("weblauncher.cullScale", "0.6"));

	@Inject(method = "createProjectionMatrixForCulling", at = @At("RETURN"))
	private void weblauncher$widen(CallbackInfoReturnable<Matrix4f> cir) {
		Matrix4f m = cir.getReturnValue();
		m.m00(m.m00() * MARGIN).m11(m.m11() * MARGIN);
	}
}
