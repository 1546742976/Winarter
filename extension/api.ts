// Firefox implements promise-based methods on browser.*. Chromium uses chrome.*.
declare const __SAFARI__: boolean;
export const safari = __SAFARI__;
export const web =
  (globalThis as typeof globalThis & { browser?: typeof chrome }).browser ??
  chrome;
