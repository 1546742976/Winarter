import { web } from "./api";
import { id } from "./id.json";

function parts(version: string) {
  if (!/^(0|[1-9]\d{0,4})(\.(0|[1-9]\d{0,4})){2}$/.test(version)) return;
  const numbers = version.split(".").map(Number);
  if (numbers.every((v) => v <= 65535))
    return numbers.reduce((a, b) => a * 65536 + b, 0);
}

// Check both the running extension manifest and the in-memory JS build.
// Only read the extension's own files. A copied extension in another folder
// must not loop on a newer desktop version that it cannot actually load.
export async function syncEdge(target: string, worker: string, retry = false) {
  if (!/Edg\//.test(navigator.userAgent) || web.runtime.id !== id) return;
  const live = web.runtime.getManifest().version;
  if (!retry && live === target && worker === target) return;
  const next = parts(target);
  if (
    next === undefined ||
    (parts(live) ?? Infinity) > next ||
    (parts(worker) ?? Infinity) > next
  )
    return;
  const { edgeReload } = await web.storage.local.get("edgeReload");
  if (!retry && edgeReload === target) return;
  const response = await fetch(web.runtime.getURL("manifest.json"), {
    cache: "no-store",
  });
  if (!response.ok) return;
  const disk = await response.json();
  if (disk.name !== "Winarter" || disk.version !== target) return;
  // Survive a failed reload or a stale service worker coming back to life.
  await web.storage.local.set({ edgeReload: target });
  web.runtime.reload();
}
