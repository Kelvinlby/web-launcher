// Lets Node run the TypeScript here. Node can do it alone, but not as Debian and Ubuntu build it.
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import { transformSync } from "rolldown/utils";

registerHooks({
  load(url, context, next) {
    if (!url.startsWith("file:") || !url.endsWith(".ts")) return next(url, context);
    const file = fileURLToPath(url);
    const { code, errors } = transformSync(file, readFileSync(file, "utf8"));
    if (errors.length) throw new Error(errors[0].message);
    return { format: "module", source: code, shortCircuit: true };
  },
});
