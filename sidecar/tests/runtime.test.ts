import { describe, expect, test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ModelRuntime } from "@earendil-works/pi-coding-agent";
import { CompleteService } from "../complete.ts";
import { registerInceptionProvider } from "../inception.ts";
import { registerInferxProvider } from "../inferx.ts";
import { ProviderService } from "../providers.ts";

type Frame = Record<string, unknown>;

async function withRuntime(run: (runtime: ModelRuntime) => Promise<void>) {
  const directory = await mkdtemp(join(tmpdir(), "docfoo-pi-runtime-"));
  try {
    const runtime = await ModelRuntime.create({
      authPath: join(directory, "auth.json"),
      modelsPath: join(directory, "models.json"),
      modelsStorePath: join(directory, "models-store.json"),
      allowModelNetwork: false,
      refreshOnCreate: false,
    });
    await run(runtime);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

describe("pinned Pi runtime compatibility", () => {
  test("bundled providers register and local credentials support list/set/logout", async () => {
    await withRuntime(async (runtime) => {
      registerInceptionProvider(runtime);
      registerInferxProvider(runtime);
      expect(runtime.getRegisteredProviderIds()).toContain("inception");
      expect(runtime.getRegisteredProviderIds()).toContain("inferx");

      const frames: Frame[] = [];
      const service = new ProviderService(runtime, (frame) => frames.push(frame as Frame));
      await service.set("set", "inferx", "unused-offline-fixture");
      expect(frames.pop()).toEqual({
        type: "auth_set_response",
        requestId: "set",
        success: true,
      });
      await service.status("status", "inferx");
      const status = frames.pop();
      expect(status?.success).toBe(true);
      expect(status?.providers).toMatchObject([{ id: "inferx", configured: true }]);
      await service.list("list");
      const list = frames.pop();
      expect(list?.success).toBe(true);
      expect(list?.providers).toEqual(
        expect.arrayContaining([expect.objectContaining({ id: "inception" })]),
      );
      await service.logout("logout", "inferx");
      expect(frames.pop()).toEqual({
        type: "auth_logout_response",
        requestId: "logout",
        success: true,
      });
      expect(await runtime.listCredentials()).toEqual([]);
    });
  });

  test("completion and streaming preserve request options and JSONL response frames", async () => {
    const requests: Record<string, unknown>[] = [];
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      async fetch(request) {
        if (new URL(request.url).pathname !== "/v1/chat/completions") {
          return new Response("unexpected fixture path", { status: 404 });
        }
        const body = (await request.json()) as Record<string, unknown>;
        requests.push(body);
        const chunks = [
          {
            choices: [
              { index: 0, delta: { role: "assistant", content: "Offline " }, finish_reason: null },
            ],
          },
          { choices: [{ index: 0, delta: { content: "answer" }, finish_reason: null }] },
          {
            choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
            usage: { prompt_tokens: 10, completion_tokens: 2, total_tokens: 12 },
          },
        ];
        return new Response(
          chunks.map((chunk) => `data: ${JSON.stringify(chunk)}\n\n`).join("") + "data: [DONE]\n\n",
          {
            headers: { "Content-Type": "text/event-stream" },
          },
        );
      },
    });
    try {
      await withRuntime(async (runtime) => {
        runtime.registerProvider("docfoo-loopback", {
          name: "Offline loopback fixture",
          baseUrl: `http://127.0.0.1:${server.port}/v1`,
          api: "openai-completions",
          apiKey: "unused-offline-fixture",
          models: [
            {
              id: "fixture",
              name: "Fixture",
              reasoning: true,
              input: ["text", "image"],
              cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
              contextWindow: 8192,
              maxTokens: 128,
              compat: {
                supportsDeveloperRole: false,
                maxTokensField: "max_tokens",
                supportsReasoningEffort: true,
              },
            },
            {
              id: "text-only",
              name: "Text Only",
              reasoning: false,
              input: ["text"],
              cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
              contextWindow: 4096,
              maxTokens: 64,
            },
          ],
        });
        const catalog: Frame[] = [];
        await new ProviderService(runtime, (frame) => catalog.push(frame as Frame)).list("catalog");
        const providers = catalog[0]?.providers as { id: string; models: unknown[] }[];
        expect(
          providers.find((provider) => provider.id === "docfoo-loopback")?.models,
        ).toMatchObject([
          {
            id: "fixture",
            input: ["text", "image"],
            reasoning: true,
            contextWindow: 8192,
            maxTokens: 128,
          },
          {
            id: "text-only",
            input: ["text"],
            reasoning: false,
            contextWindow: 4096,
            maxTokens: 64,
          },
        ]);
        const frames: Frame[] = [];
        const service = new CompleteService(runtime, (frame) => frames.push(frame as Frame));
        for (const stream of [false, true]) {
          const requestId = stream ? "stream" : "complete";
          frames.length = 0;
          await service.handle({
            requestId,
            model: "docfoo-loopback/fixture",
            messages: [
              { role: "system", content: "Answer briefly." },
              {
                role: "user",
                content: [
                  { type: "text", text: "Read this." },
                  { type: "image_url", image_url: { url: "data:image/png;base64,aGVsbG8=" } },
                ],
              },
            ],
            maxTokens: 512,
            reasoning: "low",
            responseFormat: { type: "json_object" },
            stream,
          });
          expect(frames.at(-1)).toEqual({
            type: "complete_response",
            requestId,
            success: true,
            text: "Offline answer",
          });
          expect(
            frames
              .filter((frame) => frame.type === "stream_delta")
              .map((frame) => frame.text)
              .join(""),
          ).toBe(stream ? "Offline answer" : "");
          expect(requests.at(-1)).toMatchObject({
            model: "fixture",
            stream: true,
            max_tokens: 128,
            reasoning_effort: "low",
            response_format: { type: "json_object" },
            messages: [
              { role: "system", content: "Answer briefly." },
              {
                role: "user",
                content: [
                  { type: "text", text: "Read this." },
                  { type: "image_url", image_url: { url: "data:image/png;base64,aGVsbG8=" } },
                ],
              },
            ],
          });
        }
        expect(requests).toHaveLength(2);
      });
    } finally {
      await server.stop(true);
    }
  });
});
