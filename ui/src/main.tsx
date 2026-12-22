import { render } from "preact";
import { App } from "./app.tsx";
import { startRouter } from "./router.ts";
import { checkAuth, startLive } from "./state.ts";
import "./style.css";

startRouter();
startLive();
void checkAuth();
// A file dropped beside the drop area would otherwise replace the page.
for (const type of ["dragover", "drop"]) addEventListener(type, (e) => e.preventDefault());
render(<App />, document.getElementById("app")!);
