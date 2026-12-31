import { unlinkSync } from "node:fs";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { CompleteService } from "./complete.js";
import { AuthService } from "./auth.js";
import { INCEPTION_PROVIDER_ID, registerInceptionProvider } from "./inception.js";
import { INFERX_PROVIDER_ID, registerInferxProvider } from "./inferx.js";
import { ProviderService } from "./providers.js";
import { createRuntime } from "./runtime.js";

const AGENT_DIR = resolve(process.env.DOCFOO_AGENT_DIR || join(process.cwd(), ".agent"));

interface Target {
  write(chunk: string): unknown;
}

let outputTail = Promise.resolve();
let fallbackTarget: Target | null = null;
const owners = new Map<string, Target>();

export function emit(value: unknown): void {
  const frame = value as { requestId?: unknown };
  const requestId = typeof frame.requestId === "string" ? frame.requestId : "";
  const target = (requestId ? owners.get(requestId) : undefined) ?? fallbackTarget;
  if (!target) return; // no sink, or the owning connection already closed
  const line = JSON.stringify(value) + "\n";
  outputTail = outputTail
    .then(
      () =>
        new Promise<void>((done) => {
          target.write(line);
          done();
        }),
    )
    .catch(() => {});
}

export function errorText(error: unknown): string {
  if (!(error instanceof Error)) return String(error);
  const parts: string[] = [];
  let current: unknown = error;
  for (let depth = 0; depth < 4 && current instanceof Error; depth++) {
    const message = current.message || current.name;
    if (message && !parts.some((part) => part.includes(message))) parts.push(message);
    current = (current as { cause?: unknown }).cause;
  }
  return parts.join(": ") || String(error);
}

function argValue(name: string): string | undefined {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function parseRequest(line: string): Record<string, unknown> | null {
  const trimmed = line.trim();
  if (!trimmed) return null;
  try {
    return JSON.parse(trimmed) as Record<string, unknown>;
  } catch {
    return null; // malformed frames are ignored
  }
}

async function main(): Promise<void> {
  const runtime = await createRuntime(AGENT_DIR);

  const bundledProviders = [
    [INCEPTION_PROVIDER_ID, registerInceptionProvider],
    [INFERX_PROVIDER_ID, registerInferxProvider],
  ] as const;
  const registeredProviderIds: string[] = [];
  for (const [providerId, register] of bundledProviders) {
    try {
      register(runtime);
      registeredProviderIds.push(providerId);
    } catch (error) {
      process.stderr.write(`docfoo-agent: ${providerId} provider failed: ${errorText(error)}\n`);
    }
  }

  async function discoverBundledCatalogs(): Promise<void> {
    if (registeredProviderIds.length === 0) return;
    try {
      const result = await runtime.refresh({
        allowNetwork: true,
        providers: registeredProviderIds,
      });
      const providers = runtime.getProviders();
      for (const [providerId, error] of result.errors) {
        const provider = providers.find((candidate) => candidate.id === providerId);
        if (provider && provider.getModels().length === 0) {
          process.stderr.write(`docfoo-agent: ${providerId}: ${error.message}\n`);
        }
      }
    } catch (error) {
      process.stderr.write(`docfoo-agent: provider catalog refresh failed: ${errorText(error)}\n`);
    }
  }

  async function ensureBundledCatalogs(): Promise<void> {
    const providers = runtime.getProviders();
    const needsDiscovery = registeredProviderIds.some((providerId) => {
      const provider = providers.find((candidate) => candidate.id === providerId);
      return provider !== undefined && provider.getModels().length === 0;
    });
    if (needsDiscovery) await discoverBundledCatalogs();
  }

  const complete = new CompleteService(runtime, emit);
  const providers = new ProviderService(runtime, emit);
  const auth = new AuthService(runtime, emit);

  async function handle(request: Record<string, unknown>): Promise<void> {
    const requestId = typeof request.requestId === "string" ? request.requestId : "";
    try {
      switch (request.type) {
        case "complete":
          await ensureBundledCatalogs();
          await complete.handle(request);
          break;
        case "cancel":
          auth.cancel(requestId);
          complete.cancel(request);
          break;
        case "models":
          if (request.refresh !== true) await discoverBundledCatalogs();
          await providers.list(requestId, request.refresh === true);
          break;
        case "auth_status":
          await providers.status(
            requestId,
            typeof request.provider === "string" ? request.provider : undefined,
          );
          break;
        case "auth_set":
          await providers.set(requestId, String(request.provider ?? ""), String(request.key ?? ""));
          break;
        case "auth_login":
          await auth.login(requestId, String(request.provider ?? ""));
          break;
        case "auth_input":
          auth.answer(
            String(request.loginRequestId ?? ""),
            String(request.promptId ?? ""),
            String(request.value ?? ""),
          );
          break;
        case "auth_logout":
          await providers.logout(requestId, String(request.provider ?? ""));
          break;
        case "ping":
          emit({ type: "pong", requestId, agentDir: AGENT_DIR });
          break;
        default:
          emit({
            type: "error_response",
            requestId,
            success: false,
            error: `unknown request type "${String(request.type)}"`,
          });
      }
    } catch (error) {
      emit({ type: "error_response", requestId, success: false, error: errorText(error) });
    }
  }

  function dispatch(socket: Target | null, line: string): void {
    const request = parseRequest(line);
    if (!request) return;
    const requestId = typeof request.requestId === "string" ? request.requestId : "";
    // Input/cancel frames belong to the existing login/completion owner.
    if (request.type === "auth_input" || request.type === "cancel") {
      if (!socket || owners.get(String(request.loginRequestId ?? requestId)) === socket) {
        void handle(request);
      }
      return;
    }
    if (socket && requestId) owners.set(requestId, socket);
    void handle(request).finally(() => {
      if (requestId) owners.delete(requestId);
    });
  }

  const socketPath = argValue("--socket");
  if (socketPath) {
    try {
      unlinkSync(socketPath); // drop a stale socket from a previous run
    } catch {
    }
    const buffers = new WeakMap<object, string>();
    Bun.listen({
      unix: socketPath,
      socket: {
        open(ws) {
          buffers.set(ws, "");
        },
        data(ws, data) {
          const text = (buffers.get(ws) ?? "") + data.toString();
          const lines = text.split("\n");
          buffers.set(ws, lines.pop() ?? "");
          for (const line of lines) dispatch(ws as unknown as Target, line);
        },
        close(ws) {
          buffers.delete(ws);
          for (const [id, target] of owners) {
            if (target === (ws as unknown as Target)) {
              auth.cancel(id);
              owners.delete(id);
            }
          }
        },
        drain() {},
      },
    });
    process.stderr.write(`docfoo-agent listening on ${socketPath}\n`);
    return;
  }

  fallbackTarget = process.stdout;
  emit({ type: "ready", version: "0.2.0" });

  const lines = createInterface({ input: process.stdin, terminal: false });
  lines.on("line", (line) => dispatch(null, line));
  lines.on("close", () => process.exit(0));
}

main().catch((error) => {
  emit({ type: "fatal", message: errorText(error) });
  process.exit(1);
});
