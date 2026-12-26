import { web } from "./api";
import { syncEdge } from "./edgeUpdate";
import { version } from "../package.json";

// Versions through 0.1.12 cannot handle a reload request over their port.
// This private, bundled page is launched in a separate app window by Windows.
// A user opening the URL on its own must never have their tab closed.
const { hash, href } = location;
if (
  /^#(update|retry)-[0-9a-f]{32}$/.test(hash) &&
  href === web.runtime.getURL("edge-update.html") + hash
) {
  void syncEdge(
    version,
    web.runtime.getManifest().version,
    hash.startsWith("#retry-"),
  ).finally(() => window.close());
}
