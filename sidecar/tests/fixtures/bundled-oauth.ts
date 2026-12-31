// Compiled and executed outside node_modules; never uses a real account/network.
import { createRuntime } from "../../runtime.ts";

async function main() {
  const runtime = await createRuntime(process.argv[2]!, { allowNetwork: false });
  const auth = await runtime.getAuth("openai-codex");
  if (auth?.auth.apiKey !== "unused-offline-bundled-oauth") {
    throw new Error("Bundled Codex OAuth did not resolve the offline fixture credential");
  }
  process.stdout.write(JSON.stringify({ ok: true, provider: "openai-codex" }) + "\n");
}

main().catch((error) => {
  process.stderr.write(String(error) + "\n");
  process.exitCode = 1;
});
