// Minimal ambient globals guaranteed by the QuickJS plugin UI VM.
// Kept intentionally narrow (no DOM `window`/`document`/`HTMLElement`).
declare function setTimeout(callback: (...args: unknown[]) => void, delayMs?: number): number;
declare function clearTimeout(id: number | undefined): void;
declare const console: {
  log(...args: unknown[]): void;
  warn(...args: unknown[]): void;
  error(...args: unknown[]): void;
};
