// Minimal globals exposed by `apps/desktop/src/plugins/vm/{globals,timers}.rs`.
// Intentionally excludes DOM, Node, NSH UI globals, and ambient networking.

interface AbortEvent {
  readonly type: "abort";
  readonly target: AbortSignal;
}

type AbortListener = (event: AbortEvent) => void;

declare class AbortSignal {
  readonly aborted: boolean;
  addEventListener(type: "abort", listener: AbortListener): void;
  removeEventListener(type: "abort", listener: AbortListener): void;
}

declare class AbortController {
  readonly signal: AbortSignal;
  abort(): void;
}

declare class URL {
  constructor(value: string);
  readonly href: string;
  readonly protocol: string;
  readonly username: string;
  readonly password: string;
  readonly hostname: string;
  readonly origin: string;
  toString(): string;
}

declare const console: {
  log(...data: unknown[]): void;
  info(...data: unknown[]): void;
  warn(...data: unknown[]): void;
  error(...data: unknown[]): void;
  debug(...data: unknown[]): void;
};

declare function setTimeout(callback: () => void, delay?: number): number;
declare function setInterval(callback: () => void, delay?: number): number;
declare function clearTimeout(id: number): void;
declare function clearInterval(id: number): void;
