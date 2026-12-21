// Firefox implements promise-based methods on browser.*. Chromium uses chrome.*.
export const web =
  (globalThis as typeof globalThis & { browser?: typeof chrome }).browser ??
  chrome;
