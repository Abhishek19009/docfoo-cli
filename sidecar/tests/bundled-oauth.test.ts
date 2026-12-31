import { expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

test("standalone executable embeds Codex OAuth derivation without network or credentials", async () => {
  const directory = await mkdtemp(join(tmpdir(), "docfoo-bundled-oauth-"));
  try {
    await writeFile(
      join(directory, "auth.json"),
      JSON.stringify({
        "openai-codex": {
          type: "oauth",
          access: "unused-offline-bundled-oauth",
          refresh: "unused-offline-refresh",
          expires: Date.now() + 3600_000,
        },
      }),
    );
    const binary = join(
      directory,
      process.platform === "win32" ? "oauth-fixture.exe" : "oauth-fixture",
    );
    const fixture = new URL("./fixtures/bundled-oauth.ts", import.meta.url);
    const build = Bun.spawn(
      [
        process.execPath,
        "build",
        "--compile",
        "--minify",
        "--bytecode",
        fileURLToPath(fixture),
        "--outfile",
        binary,
      ],
      {
        stdout: "pipe",
        stderr: "pipe",
      },
    );
    const [buildOut, buildErr, buildCode] = await Promise.all([
      new Response(build.stdout).text(),
      new Response(build.stderr).text(),
      build.exited,
    ]);
    expect(buildCode, `${buildOut}\n${buildErr}`).toBe(0);
    const run = Bun.spawn([binary, directory], { cwd: directory, stdout: "pipe", stderr: "pipe" });
    const [stdout, stderr, code] = await Promise.all([
      new Response(run.stdout).text(),
      new Response(run.stderr).text(),
      run.exited,
    ]);
    expect(code, stderr).toBe(0);
    expect(JSON.parse(stdout)).toEqual({ ok: true, provider: "openai-codex" });
    expect(stdout).not.toContain("unused-offline-bundled-oauth");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);
