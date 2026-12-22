package weblauncher.bench;

import java.util.List;
import java.util.function.IntConsumer;
import net.minecraft.client.InactivityFpsLimit;
import net.minecraft.client.Minecraft;
import net.minecraft.client.gui.screens.TitleScreen;
import net.minecraft.client.gui.screens.inventory.InventoryScreen;
import net.minecraft.client.gui.screens.worldselection.SelectWorldScreen;
import net.minecraft.client.server.IntegratedServer;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import weblauncher.render.RemoteDevice;

/** Plays fixed scenes in a fixed-seed world and labels them in the stream. On with -Dweblauncher.bench=true. */
public final class Bench {
	private static final boolean ON = Boolean.getBoolean("weblauncher.bench");
	private static final int SETTLE = 60, MEASURE = 100;

	private record Scene(String name, Runnable setup, IntConsumer tick) {
	}

	private static final Minecraft MC = Minecraft.getInstance();
	private static final IntConsumer STILL = t -> {
	};
	private static final List<Scene> SCENES = List.of(
		new Scene("idle", () -> run("time set noon", "weather clear", "tp @a ~ ~ ~ 0 10"), STILL),
		new Scene("look", () -> {
		}, t -> turn(6)),
		new Scene("village", () -> run("place structure minecraft:village_plains ~ ~ ~40", "tp @a ~ ~12 ~ 0 20"), t -> turn(1)),
		new Scene("mobs100", () -> {
			for (int i = 0; i < 100; i++) {
				run("execute at @p run summon minecraft:" + List.of("cow", "zombie", "sheep", "villager").get(i % 4) + " ~" + (i % 10 - 5) * 1.5 + " ~ ~" + (6 + i / 10 * 1.5)
					+ " {PersistenceRequired:1b}");
			}
			run("tp @a ~ ~ ~ 0 20");
		}, STILL),
		new Scene("inventory", () -> MC.gui.setScreen(new InventoryScreen(MC.player)), STILL),
		// Meshes drawn from back to front, which bring their own index buffers, next to particles in the same vertex buffer.
		new Scene("sorted", () -> {
			MC.gui.setScreen(null);
			run("kill @e[type=!player]", "item replace entity @s weapon.mainhand with diamond_sword[enchantment_glint_override=true]");
			for (int i = 0; i < 24; i++) {
				run("execute at @p run summon minecraft:" + List.of("slime", "enderman", "zombie", "allay").get(i % 4) + " ~" + (i % 6 - 3) * 1.5 + " ~ ~" + (4 + i / 6 * 1.5)
					+ " {PersistenceRequired:1b,equipment:{head:{id:diamond_helmet,components:{enchantment_glint_override:true}}}}");
			}
		}, t -> {
			if (t % 4 == 0) run("particle minecraft:large_smoke ~ ~1 ~4 2 1 1 0.02 20 force");
		}),
		new Scene("fly33", () -> {
			run("gamemode spectator @a", "tp @a ~ 130 ~ 0 25");
		}, t -> MC.player.setPos(MC.player.getX(), MC.player.getY(), MC.player.getZ() + 1.65)));

	private static int scene = -1, ticks;
	private static boolean opened;

	private Bench() {
	}

	public static void tick(Minecraft mc) {
		if (!ON) return;
		if (!opened) {
			if (!(mc.gui.screen() instanceof TitleScreen title) || mc.gui.overlay() != null) return;
			opened = true;
			mc.options.inactivityFpsLimit().set(InactivityFpsLimit.MINIMIZED);
			mark("join");
			mc.createWorldOpenFlows().createFreshLevel("bench-" + System.currentTimeMillis(),
				new LevelSettings("bench", GameType.CREATIVE, LevelSettings.DifficultySettings.DEFAULT, true, WorldDataConfiguration.DEFAULT),
				SelectWorldScreen.TEST_OPTIONS, WorldPresets::createNormalWorldDimensions, title);
			return;
		}
		if (mc.player == null || mc.level == null) return;
		ticks++;
		if (scene < 0) {
			if (ticks >= 200) next(); // terrain has to finish loading first, or it would count against the first scene
			return;
		}
		Scene now = SCENES.get(scene);
		if (ticks == SETTLE) mark(now.name);
		if (ticks > SETTLE) now.tick.accept(ticks - SETTLE);
		if (ticks == SETTLE + MEASURE) next();
	}

	private static void next() {
		ticks = 0;
		scene++;
		if (scene == SCENES.size()) {
			mark("end");
			MC.stop();
			scene = 0;
			return;
		}
		mark("settle-" + SCENES.get(scene).name);
		SCENES.get(scene).setup.run();
	}

	private static void turn(float degrees) {
		MC.player.setYRot(MC.player.getYRot() + degrees);
	}

	private static void run(String... commands) {
		IntegratedServer server = MC.getSingleplayerServer();
		server.execute(() -> {
			for (String command : commands) {
				server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), command.startsWith("execute") ? command : "execute as @p at @s run " + command);
			}
		});
	}

	private static void mark(String label) {
		System.out.println("[bench] " + label);
		if (RemoteDevice.currentStream() != null) RemoteDevice.currentStream().mark(label);
	}
}
