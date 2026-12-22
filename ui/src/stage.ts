import type { Status } from "./types.ts";

export type Stage = "install" | "installing" | "installFailed" | "account" | "signInAgain" | "ready" | "starting" | "running" | "stopping" | "crashed";

/** What the big button on Home is about. A living game comes first: the rest can wait until it ends. */
export function stageOf(status: Status): Stage {
  const { game, install, account } = status;
  if (game.state === "starting" || game.state === "running" || game.state === "stopping") return game.state;
  if (install.state === "missing") return "install";
  if (install.state === "running") return "installing";
  if (install.state === "failed") return "installFailed";
  if (!account) return "account";
  if (account.problem) return "signInAgain";
  return game.state === "crashed" ? "crashed" : "ready";
}
