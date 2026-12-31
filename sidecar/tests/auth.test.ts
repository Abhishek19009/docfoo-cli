import { describe, expect, test } from "bun:test";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { AuthInteraction, OAuthCredential } from "@earendil-works/pi-ai";
import { ModelRuntime } from "@earendil-works/pi-coding-agent";
import { AuthService } from "../auth.ts";
import { ProviderService } from "../providers.ts";

type Frame = Record<string, any>;
const providerId = "docfoo-offline-oauth";
const credential = (account: string): OAuthCredential => ({
  type: "oauth",
  access: `offline-access-${account}`,
  refresh: `offline-refresh-${account}`,
  expires: Date.now() + 3600_000,
});

async function withProfiles(
  run: (first: ModelRuntime, second: ModelRuntime, root: string) => Promise<void>,
) {
  const root = await mkdtemp(join(tmpdir(), "docfoo-auth-"));
  const runtime = (name: string) =>
    ModelRuntime.create({
      authPath: join(root, name, "auth.json"),
      modelsPath: null,
      modelsStorePath: join(root, name, "models-store.json"),
      allowModelNetwork: false,
      refreshOnCreate: false,
    });
  try {
    await run(await runtime("first"), await runtime("second"), root);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

function register(
  runtime: ModelRuntime,
  login: (interaction: AuthInteraction) => Promise<OAuthCredential>,
) {
  const base = runtime.getProvider("openai")!;
  runtime.registerNativeProvider({
    ...base,
    id: providerId,
    name: "Offline OAuth fixture",
    getModels: () => [],
    auth: {
      oauth: {
        name: "Offline OAuth",
        login,
        refresh: async (value) => value,
        toAuth: async (value) => ({ apiKey: value.access }),
      },
    },
  });
}

describe("OAuth bridge with pinned Pi credential storage", () => {
  test("prompts, events and persisted accounts stay isolated across profiles", async () => {
    await withProfiles(async (first, second, root) => {
      for (const [runtime, account] of [
        [first, "first"],
        [second, "second"],
      ] as const) {
        register(runtime, async (interaction) => {
          const choice = await interaction.prompt({
            type: "select",
            message: "Choose",
            options: [{ id: "browser", label: "Browser" }],
          });
          expect(choice).toBe("browser");
          interaction.notify({ type: "auth_url", url: "https://example.invalid/login" });
          interaction.notify({
            type: "device_code",
            verificationUri: "https://example.invalid/device",
            userCode: "OFFLINE",
          });
          const code = await interaction.prompt({ type: "manual_code", message: "Paste code" });
          expect(code).toBe("unused-offline-code");
          return credential(account);
        });
        const frames: Frame[] = [];
        const service = new AuthService(runtime, (value) => {
          const frame = value as Frame;
          frames.push(frame);
          if (frame.type === "auth_prompt")
            queueMicrotask(() =>
              service.answer(
                frame.requestId,
                frame.promptId,
                frame.prompt.type === "select" ? "browser" : "unused-offline-code",
              ),
            );
        });
        await service.login(account, providerId);
        expect(frames.at(-1)).toMatchObject({ type: "auth_login_response", success: true });
        expect(frames.filter((frame) => frame.type === "auth_event")).toHaveLength(2);
        const text = JSON.stringify(frames);
        expect(text).not.toContain("offline-access");
        expect(text).not.toContain("offline-refresh");
        expect(text).not.toContain("unused-offline-code");
      }
      const saved = async (name: string) =>
        JSON.parse(await readFile(join(root, name, "auth.json"), "utf8"));
      expect((await saved("first"))[providerId]).toMatchObject({
        type: "oauth",
        access: "offline-access-first",
        refresh: "offline-refresh-first",
      });
      expect((await saved("second"))[providerId]).toMatchObject({
        type: "oauth",
        access: "offline-access-second",
        refresh: "offline-refresh-second",
      });
      await first.logout(providerId);
      expect(await first.listCredentials()).toEqual([]);
      expect((await second.listCredentials()).map((row) => row.providerId)).toContain(providerId);
    });
  });

  test("a browser callback cancels pending manual input without blocking login", async () => {
    await withProfiles(async (runtime) => {
      register(runtime, async (interaction) => {
        const callback = new AbortController();
        const pending = interaction.prompt({
          type: "manual_code",
          message: "Optional code",
          signal: callback.signal,
        });
        callback.abort();
        await expect(pending).rejects.toThrow("cancelled");
        return credential("callback");
      });
      const frames: Frame[] = [];
      const service = new AuthService(runtime, (value) => frames.push(value as Frame));
      await service.login("callback", providerId);
      expect(frames.map((frame) => frame.type)).toEqual([
        "auth_prompt",
        "auth_prompt_cancel",
        "auth_login_response",
      ]);
      expect(frames.at(-1)?.success).toBe(true);
    });
  });

  test("cancel, invalid provider and failures never replace stored credentials or leak errors", async () => {
    await withProfiles(async (runtime) => {
      register(runtime, async () => credential("original"));
      await runtime.login(providerId, "oauth", { prompt: async () => "", notify: () => {} });
      register(runtime, async (interaction) => {
        await interaction.prompt({ type: "secret", message: "Input" });
        throw new Error("secret-authorization-code-and-token");
      });
      const frames: Frame[] = [];
      const service = new AuthService(runtime, (value) => {
        const frame = value as Frame;
        frames.push(frame);
        if (frame.type === "auth_prompt") queueMicrotask(() => service.cancel(frame.requestId));
      });
      await service.login("cancel", providerId);
      expect(frames.at(-1)?.success).toBe(false);
      expect((await runtime.getAuth(providerId))?.auth.apiKey).toBe("offline-access-original");
      await service.login("unknown", "not-a-provider");
      expect(frames.at(-1)?.success).toBe(false);
      register(runtime, async () => {
        throw new Error("secret-authorization-code-and-token");
      });
      await service.login("failure", providerId);
      expect(JSON.stringify(frames)).not.toContain("secret-authorization-code-and-token");
      expect((await runtime.getAuth(providerId))?.auth.apiKey).toBe("offline-access-original");
    });
  });

  test("status discovers OAuth capabilities including ChatGPT without authenticating", async () => {
    await withProfiles(async (runtime) => {
      const frames: Frame[] = [];
      const providers = new ProviderService(runtime, (value) => frames.push(value as Frame));
      await providers.status("status", "openai-codex");
      expect(frames[0]?.providers).toMatchObject([{ id: "openai-codex", loginMethods: ["oauth"] }]);
      expect(await runtime.listCredentials()).toEqual([]);
    });
  });
});
