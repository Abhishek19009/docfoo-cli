import type { ModelRuntime } from "@earendil-works/pi-coding-agent";

type ProviderConfigInput = Parameters<ModelRuntime["registerProvider"]>[1];
export type ProviderModelConfig = NonNullable<ProviderConfigInput["models"]>[number];
type RefreshModels = NonNullable<ProviderConfigInput["refreshModels"]>;
type RefreshContext = Parameters<RefreshModels>[0];
type StoredModels = NonNullable<RefreshContext["stored"]>["models"];

const CATALOG_TTL_MS = 24 * 60 * 60 * 1000;
const FETCH_TIMEOUT_MS = 10_000;

export interface RefreshCredential {
  type: string;
  key?: string;
}

export interface CatalogSource<T> {
  fetchLive: (
    credential: RefreshCredential | undefined,
    signal: AbortSignal,
  ) => Promise<T[] | null>;
  toConfig: (entry: T) => ProviderModelConfig | null;
}

export function isApiEntry<T>(value: unknown): value is T {
  const row = value as { id?: unknown; contextWindow?: unknown };
  return (
    typeof row?.id === "string" && row.id.length > 0 && typeof row.contextWindow === "undefined"
  );
}

function restoredEntries<T>(
  stored: readonly unknown[] | undefined,
  isEntry: (value: unknown) => value is T,
): T[] | null {
  if (!stored || stored.length === 0) return null;
  if (!stored.every((entry) => isEntry(entry))) return null;
  return stored as T[];
}

export function createCatalogRefresh<T>(source: CatalogSource<T>): RefreshModels {
  return async (context: RefreshContext) => {
    const entries = restoredEntries<T>(context.stored?.models, isApiEntry<T>);
    const configs = (rows: readonly T[]): ProviderModelConfig[] =>
      rows.flatMap((entry) => {
        const config = source.toConfig(entry);
        return config ? [config] : [];
      });
    const checkedAt = context.stored?.checkedAt;
    const stale =
      entries === null || checkedAt === undefined || Date.now() - checkedAt >= CATALOG_TTL_MS;
    if (!context.allowNetwork || context.signal.aborted || (!context.force && !stale)) {
      return configs(entries ?? []);
    }
    try {
      const signal = AbortSignal.any([context.signal, AbortSignal.timeout(FETCH_TIMEOUT_MS)]);
      const live = await source.fetchLive(context.credential, signal);
      if (!live || live.length === 0) return configs(entries ?? []);
      await context.publish({
        persist: {
          models: live as unknown as StoredModels,
          checkedAt: Date.now(),
          lastModified: Date.now(),
        },
      });
      return configs(live);
    } catch {
      return configs(entries ?? []);
    }
  };
}
