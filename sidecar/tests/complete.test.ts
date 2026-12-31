import { describe, expect, test } from "bun:test";
import { CompleteService } from "../complete.ts";

async function response(message: unknown, allowEmptyResponse = false, fail?: Error) {
  const frames: any[] = [];
  let calls = 0;
  const runtime = {
    getModel: () => ({
      id: "vision",
      provider: "test",
      api: "openai-completions",
      maxTokens: 8192,
    }),
    completeSimple: async () => {
      calls++;
      if (fail) throw fail;
      return message;
    },
  };
  const service = new CompleteService(runtime as never, (frame) => frames.push(frame));
  await service.handle({
    requestId: "test",
    model: "test/vision",
    prompt: "OCR",
    allowEmptyResponse,
  });
  return { frame: frames[0], calls };
}

describe("scan empty-response boundary", () => {
  test("normal queries still reject successful empty output", async () => {
    const { frame } = await response({ stopReason: "stop", content: [] });
    expect(frame.success).toBe(false);
    expect(frame.error).toContain("empty response");
  });
  test("scan opt-in preserves genuine empty output", async () => {
    const { frame, calls } = await response({ stopReason: "stop", content: [] }, true);
    expect(frame.success).toBe(true);
    expect(frame.text).toBe("");
    expect(calls).toBe(1);
  });
  test("scan opt-in cannot turn a provider error into empty success", async () => {
    const { frame, calls } = await response(
      { stopReason: "error", errorMessage: "503 provider unavailable", content: [] },
      true,
    );
    expect(frame.success).toBe(false);
    expect(frame.error).toBe("503 provider unavailable");
    expect(calls).toBe(1); // retries belong to the pipeline, not the sidecar
  });
  test("transport causes remain available to retry classification", async () => {
    const { frame } = await response(
      undefined,
      true,
      new Error("fetch failed", { cause: new Error("ECONNREFUSED") }),
    );
    expect(frame.success).toBe(false);
    expect(frame.error).toContain("fetch failed");
    expect(frame.error).toContain("ECONNREFUSED");
  });
  test("truncated and reasoning-only token-limited scans both stop", async () => {
    for (const content of [[], [{ type: "text", text: "unfinished" }]]) {
      const { frame } = await response({ stopReason: "length", content }, true);
      expect(frame.success).toBe(false);
      expect(frame.error).toContain("output token limit");
    }
  });
  test("scan opt-in does not hide an aborted request", async () => {
    const { frame } = await response({ stopReason: "aborted", content: [] }, true);
    expect(frame.success).toBe(false);
    expect(frame.error).toBe("cancelled");
  });
});
