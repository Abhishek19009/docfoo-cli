import type { AuthPrompt } from "@earendil-works/pi-ai";
import type { ModelRuntime } from "@earendil-works/pi-coding-agent";

type Emit = (value: unknown) => void;
interface Login {
  controller: AbortController;
  prompts: Map<string, (value: string) => void>;
}

export class AuthService {
  private readonly logins = new Map<string, Login>();
  private sequence = 0;

  constructor(
    private readonly runtime: ModelRuntime,
    private readonly emit: Emit,
  ) {}

  async login(requestId: string, providerId: string): Promise<void> {
    const provider = this.runtime.getProvider(providerId);
    if (!provider?.auth.oauth) {
      this.emit({
        type: "auth_login_response",
        requestId,
        success: false,
        error: "Provider does not support OAuth login; use auth --status to see login methods",
      });
      return;
    }
    const login: Login = { controller: new AbortController(), prompts: new Map() };
    this.logins.set(requestId, login);
    const timer = setTimeout(() => login.controller.abort(), 10 * 60_000);
    try {
      await this.runtime.login(
        providerId,
        "oauth",
        {
          signal: login.controller.signal,
          notify: (event) => this.emit({ type: "auth_event", requestId, event }),
          prompt: (prompt) => this.prompt(requestId, login, prompt),
        },
        { agentName: "docfoo" },
      );
      this.emit({ type: "auth_login_response", requestId, success: true });
    } catch {
      // OAuth/provider exceptions can contain tokens, codes, or callback URLs.
      this.emit({
        type: "auth_login_response",
        requestId,
        success: false,
        error: login.controller.signal.aborted
          ? "OAuth login cancelled or timed out; no new credential was saved"
          : "OAuth login failed; retry auth --login (check account, callback and network)",
      });
    } finally {
      clearTimeout(timer);
      login.controller.abort();
      this.logins.delete(requestId);
    }
  }

  answer(requestId: string, promptId: string, value: string): void {
    this.logins.get(requestId)?.prompts.get(promptId)?.(value);
  }

  cancel(requestId: string): void {
    this.logins.get(requestId)?.controller.abort();
  }

  private prompt(requestId: string, login: Login, prompt: AuthPrompt): Promise<string> {
    const promptId = String(++this.sequence);
    return new Promise((resolve, reject) => {
      const finish = (value?: string) => {
        login.prompts.delete(promptId);
        prompt.signal?.removeEventListener("abort", abort);
        login.controller.signal.removeEventListener("abort", abort);
        if (value === undefined) {
          this.emit({ type: "auth_prompt_cancel", requestId, promptId });
          reject(new Error("Login prompt cancelled"));
        } else resolve(value);
      };
      const abort = () => finish();
      if (login.controller.signal.aborted || prompt.signal?.aborted) return abort();
      login.prompts.set(promptId, (value) => {
        if (prompt.type === "select" && !prompt.options.some((option) => option.id === value)) {
          return abort();
        }
        finish(value);
      });
      prompt.signal?.addEventListener("abort", abort, { once: true });
      login.controller.signal.addEventListener("abort", abort, { once: true });
      // Explicit projection: never serialize AbortSignal or credential data.
      const { signal: _, ...publicPrompt } = prompt;
      this.emit({ type: "auth_prompt", requestId, promptId, prompt: publicPrompt });
    });
  }
}
