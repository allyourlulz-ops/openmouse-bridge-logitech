// The local panel checks no external release feed: Bridge (Logitech build)
// updates itself, panel included, from its own release feed. Everything but
// the GitHub lookup is upstream's.
export { compareVersions, type GitHubRelease, type UpdateState } from "../../src/features/bridge/updates.ts";
import type { GitHubRelease } from "../../src/features/bridge/updates.ts";

export async function latestRelease(_repository: string, _signal?: AbortSignal): Promise<GitHubRelease | null> {
  return null;
}
