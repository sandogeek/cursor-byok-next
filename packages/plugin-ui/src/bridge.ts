import { useEffect, useRef, useState } from "react";
import type {
  HostParams,
  JsonValue,
  PluginEventMessage,
  UiInboundMessage,
  UiOutboundMessage,
} from "./protocol.ts";

export interface ViewTransport {
  params: HostParams;
  sendUi(message: UiOutboundMessage): void;
  callHost(method: string, payload: Record<string, JsonValue>): Promise<JsonValue>;
  onHostMessage(listener: (message: UiInboundMessage) => void): () => void;
}

interface GlobalViewBridge {
  params: HostParams;
  sendUi(frameJson: string): void;
  callHost(method: string, payloadJson: string): Promise<string>;
  onHostMessage(listener: (frameJson: string) => void): () => void;
}

function resolveGlobalBridge(): GlobalViewBridge | undefined {
  return (globalThis as { __byokViewHost?: GlobalViewBridge }).__byokViewHost;
}

export function createGlobalTransport(): ViewTransport {
  const bridge = resolveGlobalBridge();
  if (!bridge) {
    throw new Error("plugin view transport is unavailable outside a plugin UI runtime");
  }
  return {
    params: bridge.params,
    sendUi(message) {
      bridge.sendUi(JSON.stringify(message));
    },
    async callHost(method, payload) {
      const raw = await bridge.callHost(method, JSON.stringify(payload));
      return JSON.parse(raw) as JsonValue;
    },
    onHostMessage(listener) {
      return bridge.onHostMessage((raw) => {
        listener(JSON.parse(raw) as UiInboundMessage);
      });
    },
  };
}

type EnvListener = (params: HostParams) => void;
type EventListener = (frame: PluginEventMessage) => void;

const envListeners = new Set<EnvListener>();
const eventListeners = new Map<string, Set<EventListener>>();

let currentParams: HostParams | null = null;

function activeParams(): HostParams {
  if (currentParams) return currentParams;
  const bridge = resolveGlobalBridge();
  if (bridge) {
    currentParams = { ...bridge.params };
    return currentParams;
  }
  return { pluginId: "", viewId: "" };
}

export function __notifyHostInbound(message: UiInboundMessage): void {
  if (message.type === "plugin.env") {
    const next: HostParams = {
      ...activeParams(),
      ...(message.params ?? {}),
      ...(message.appearance ? { appearance: message.appearance } : {}),
      ...(message.locale ? { locale: message.locale } : {}),
    };
    currentParams = next;
    for (const listener of envListeners) {
      listener(next);
    }
    return;
  }
  if (message.type === "plugin.event") {
    const specific = eventListeners.get(message.event);
    if (specific) {
      for (const listener of specific) listener(message);
    }
    const wildcard = eventListeners.get("*");
    if (wildcard) {
      for (const listener of wildcard) listener(message);
    }
  }
}

export function __setActiveParams(params: HostParams): void {
  currentParams = { ...params };
}

export type PluginCallResult<T = JsonValue> = {
  ok: boolean;
  seq: number;
  result: T;
};

/** One operation a plugin View may run against its own plugin's business state. */
export type BusinessOperation = "snapshot" | "submit" | "remove" | "refresh";

/**
 * The reply to a business call. A mutation answers with the fresh, credential-free
 * snapshot; `seq` orders it against `resources.changed` events.
 */
export type BusinessResult<T = JsonValue> = {
  ok: boolean;
  seq: number;
  snapshot: T;
};

/** The event a View subscribes to for business state changes. */
export const BUSINESS_EVENT = "resources.changed";

let overrideTransport: ViewTransport | null = null;

export function __setDefaultTransport(transport: ViewTransport | null): void {
  overrideTransport = transport;
  if (transport) {
    currentParams = { ...transport.params };
  }
}

function getTransport(): ViewTransport {
  return overrideTransport ?? createGlobalTransport();
}

export const plugin = {
  async callWithSeq<T = JsonValue>(
    method: string,
    params: Record<string, JsonValue> = {},
  ): Promise<PluginCallResult<T>> {
    const reply = await getTransport().callHost("plugin.call", { method, params });
    return reply as unknown as PluginCallResult<T>;
  },

  async call<T = JsonValue>(
    method: string,
    params: Record<string, JsonValue> = {},
  ): Promise<T> {
    const reply = await plugin.callWithSeq<T>(method, params);
    return reply.result;
  },

  async sub(events: string[]): Promise<{ ok: boolean; events: string[] }> {
    const reply = await getTransport().callHost("plugin.sub", { events });
    return reply as unknown as { ok: boolean; events: string[] };
  },

  /**
   * Runs one business operation scoped to this plugin: read its resources and
   * state (`snapshot`), add a resource (`submit`), remove one (`remove`), or
   * refresh a live catalog (`refresh`). Only the session's own plugin is
   * reachable, and saved credentials never come back.
   */
  async business<T = JsonValue>(
    operation: BusinessOperation,
    params: Record<string, JsonValue> = {},
  ): Promise<BusinessResult<T>> {
    const reply = await getTransport().callHost("plugin.business", { operation, params });
    return reply as unknown as BusinessResult<T>;
  },

  on(event: string, listener: EventListener): () => void {
    let set = eventListeners.get(event);
    if (!set) {
      set = new Set();
      eventListeners.set(event, set);
    }
    set.add(listener);
    return () => {
      set?.delete(listener);
      if (set && set.size === 0) {
        eventListeners.delete(event);
      }
    };
  },

  async openUrl(url: string): Promise<{ ok: boolean }> {
    const reply = await getTransport().callHost("plugin.openUrl", { url });
    return reply as unknown as { ok: boolean };
  },
};

export function useHostParams<T extends HostParams = HostParams>(): T {
  const [params, setParams] = useState<HostParams>(() => activeParams());
  useEffect(() => {
    setParams(activeParams());
    const listener: EnvListener = (next) => setParams(next);
    envListeners.add(listener);
    return () => {
      envListeners.delete(listener);
    };
  }, []);
  return params as T;
}

export function usePluginEvent(event: string, handler: EventListener): void {
  const ref = useRef(handler);
  ref.current = handler;
  useEffect(() => {
    return plugin.on(event, (frame) => ref.current(frame));
  }, [event]);
}
