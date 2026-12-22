package weblauncher.mixin;

import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import net.minecraft.client.renderer.ProjectionMatrixBuffer;
import org.joml.Matrix4f;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import weblauncher.render.Input;

@Mixin(ProjectionMatrixBuffer.class)
public class ProjectionMatrixBufferMixin {
	@Unique
	private boolean weblauncher$world;

	@Inject(method = "<init>", at = @At("RETURN"))
	private void weblauncher$name(String name, CallbackInfo ci) {
		this.weblauncher$world = name.equals("level");
	}

	@Inject(method = "getBuffer(Lorg/joml/Matrix4f;)Lcom/mojang/renderpearl/api/buffers/GpuBufferSlice;", at = @At("RETURN"))
	private void weblauncher$note(Matrix4f matrix, CallbackInfoReturnable<GpuBufferSlice> cir) {
		if (this.weblauncher$world) Input.worldProjection(cir.getReturnValue());
	}
}
