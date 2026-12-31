import { join } from "node:path";
import { registerBunOAuthFlows } from "@earendil-works/pi-ai/bun-oauth";
import { ModelRuntime } from "@earendil-works/pi-coding-agent";

export async function createRuntime(agentDir: string, options: { allowNetwork?: boolean } = {}) {
  registerBunOAuthFlows();
  const allowNetwork = options.allowNetwork ?? true;
  return ModelRuntime.create({
    authPath: join(agentDir, "auth.json"),
    modelsPath: join(agentDir, "models.json"),
    modelsStorePath: join(agentDir, "models-store.json"),
    allowModelNetwork: allowNetwork,
    refreshOnCreate: allowNetwork,
  });
}
