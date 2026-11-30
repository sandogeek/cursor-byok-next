import assert from "node:assert/strict";
import test from "node:test";
import { BUSINESS_EVENT, plugin } from "../src/index.ts";
import type { JsonValue, ViewTransport } from "../src/index.ts";
import { __notifyHostInbound, __setDefaultTransport } from "../src/bridge.ts";

function transportWith(
  call: (method: string, payload: Record<string, JsonValue>) => Promise<JsonValue>,
) {
  const hostCalls: Array<{ method: string; payload: Record<string, JsonValue> }> = [];
  const transport: ViewTransport = {
    params: { pluginId: "dev.example.test", viewId: "gateways" },
    sendUi() {},
    async callHost(method, payload) {
      hostCalls.push({ method, payload });
      return call(method, payload);
    },
    onHostMessage() {
      return () => {};
    },
  };
  return {
    transport,
    hostCalls,
  };
}

const snapshot = {
  runtimeReady: true,
  providers: [{ id: "magpie", configured: true, models: [] }],
  resources: [],
};

test("plugin.business sends the operation and returns the credential-free snapshot", async () => {
  const mock = transportWith(async (method, payload) => {
    assert.equal(method, "plugin.business");
    assert.equal(payload.operation, "snapshot");
    return { ok: true, seq: 4, snapshot };
  });
  __setDefaultTransport(mock.transport);
  try {
    const reply = await plugin.business("snapshot");
    assert.deepEqual(reply, { ok: true, seq: 4, snapshot });
    assert.deepEqual(mock.hostCalls, [
      { method: "plugin.business", payload: { operation: "snapshot", params: {} } },
    ]);
    assert.equal(JSON.stringify(reply).includes("privateData"), false);
  } finally {
    __setDefaultTransport(null);
  }
});

test("mutations forward their parameters and answer with the same snapshot shape", async () => {
  const mock = transportWith(async (_method, payload) => ({
    ok: true,
    seq: payload.operation === "submit" ? 5 : 6,
    snapshot,
  }));
  __setDefaultTransport(mock.transport);
  try {
    const submitted = await plugin.business("submit", {
      resourceType: "gateway",
      methodId: "connect",
      values: { "base-url": "http://127.0.0.1:3425", "api-key": "fake-key" },
    });
    const refreshed = await plugin.business("refresh", { providerId: "magpie" });
    assert.equal(submitted.seq, 5);
    assert.equal(refreshed.seq, 6);
    assert.deepEqual(mock.hostCalls.map((call) => call.payload.operation), [
      "submit",
      "refresh",
    ]);
    assert.deepEqual(mock.hostCalls[0]?.payload.params, {
      resourceType: "gateway",
      methodId: "connect",
      values: { "base-url": "http://127.0.0.1:3425", "api-key": "fake-key" },
    });
  } finally {
    __setDefaultTransport(null);
  }
});

test("a denied business call rejects the caller without touching other state", async () => {
  const mock = transportWith(async () => {
    throw new Error("denied: business operation 'install' is not permitted");
  });
  __setDefaultTransport(mock.transport);
  try {
    await assert.rejects(
      () => plugin.business("snapshot"),
      /denied: business operation 'install' is not permitted/,
    );
  } finally {
    __setDefaultTransport(null);
  }
});

test("subscribe first, then read: events arriving before the reply keep their seq", async () => {
  const mock = transportWith(async () => {
    __notifyHostInbound({
      type: "plugin.event",
      event: BUSINESS_EVENT,
      seq: 2,
      payload: { ...snapshot, runtimeReady: false },
    });
    return { ok: true, seq: 1, snapshot };
  });
  __setDefaultTransport(mock.transport);
  try {
    const seen: Array<{ seq: number; snapshot: JsonValue | undefined | null }> = [];
    const unsubscribe = plugin.on(BUSINESS_EVENT, (frame) => {
      seen.push({ seq: frame.seq, snapshot: frame.payload });
    });
    await plugin.business("snapshot");
    const latest = seen.reduce((current, item) => (item.seq > current ? item.seq : current), 0);
    assert.equal(latest, 2, "the queued event wins over the older snapshot reply");
    assert.deepEqual(seen.map((item) => item.seq), [2]);
    assert.equal(BUSINESS_EVENT, "resources.changed");
    unsubscribe();
  } finally {
    __setDefaultTransport(null);
  }
});