import { host, mount, Scroll, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";

interface GatewayNote {
  id: string;
  title: string;
  body: string;
}

interface EventFrame {
  event: string;
  seq: number;
  payload: { notes?: GatewayNote[] };
}

interface CallReply<T> {
  ok: boolean;
  seq: number;
  result: T;
}

const params = host.params as { locale?: string; pluginId?: string; viewId?: string };
const isZh = (params.locale ?? "").toLowerCase().startsWith("zh");

const notes = signal<GatewayNote[]>([]);
const titleDraft = signal("");
const bodyDraft = signal("");
const status = signal("");
const saving = signal(false);

const queuedEvents: EventFrame[] = [];
let hydratedSeq: number | null = null;

host.on("plugin.event", (raw) => {
  const frame = raw as unknown as EventFrame;
  if (frame.event !== "notes.changed") return;
  if (hydratedSeq === null) {
    queuedEvents.push(frame);
    return;
  }
  if (frame.seq > hydratedSeq && Array.isArray(frame.payload?.notes)) {
    hydratedSeq = frame.seq;
    notes.set(frame.payload.notes);
  }
});

async function hydrate() {
  try {
    await host.call("plugin.sub", { events: ["notes.changed"] });
    const reply = await host.call<CallReply<{ notes: GatewayNote[] }>>("plugin.call", {
      method: "notes.list",
      params: {},
    });
    let latestSeq = reply.seq ?? 0;
    let current = reply.result?.notes ?? [];
    for (const queued of queuedEvents.splice(0, queuedEvents.length)) {
      if (queued.seq > latestSeq && Array.isArray(queued.payload?.notes)) {
        latestSeq = queued.seq;
        current = queued.payload.notes;
      }
    }
    hydratedSeq = latestSeq;
    notes.set(current);
  } catch (error) {
    status.set(error instanceof Error ? error.message : String(error));
  }
}

async function addNote() {
  const title = titleDraft().trim();
  if (!title || saving()) return;
  saving.set(true);
  status.set("");
  try {
    await host.call("plugin.call", {
      method: "notes.save",
      params: { title, body: bodyDraft().trim() },
    });
    titleDraft.set("");
    bodyDraft.set("");
  } catch (error) {
    status.set(error instanceof Error ? error.message : String(error));
  } finally {
    saving.set(false);
  }
}

async function clearNotes() {
  if (saving()) return;
  saving.set(true);
  status.set("");
  try {
    await host.call("plugin.call", { method: "notes.clear", params: {} });
  } catch (error) {
    status.set(error instanceof Error ? error.message : String(error));
  } finally {
    saving.set(false);
  }
}

function MagpieOverview() {
  return (
    <Scroll class="flex-1 bg-background p-4" contentClass="gap-3">
      <View class="gap-1 rounded-(--radius) border border-border bg-card p-3">
        <Text role="header" class="text-sm font-semibold text-foreground">
          {isZh ? "Magpie 工作区备注" : "Magpie Workspace Notes"}
        </Text>
        <Text class="text-xs text-muted-foreground">
          {isZh
            ? "保存在插件沙箱文件系统（context.fs）中，并通过原生通信桥实时同步。"
            : "Stored in the isolated plugin filesystem (context.fs) and synced over HostChannel."}
        </Text>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border bg-card p-3">
        <Input
          value={titleDraft()}
          placeholder={isZh ? "标题（例如：主网关维护窗口）" : "Title (e.g. Primary gateway note)"}
          onChange={({ value }) => titleDraft.set(value)}
          class="rounded-(--radius) border border-border px-2.5 py-1.5 text-sm text-foreground"
        />
        <Input
          value={bodyDraft()}
          placeholder={isZh ? "备注详情（可选）" : "Details (optional)"}
          onChange={({ value }) => bodyDraft.set(value)}
          class="rounded-(--radius) border border-border px-2.5 py-1.5 text-sm text-foreground"
        />
        <View class="flex-row gap-2">
          <Button
            disabled={saving() || !titleDraft().trim()}
            onPress={() => { void addNote(); }}
            class="rounded-(--radius) bg-primary px-3 py-1.5"
          >
            <Text class="text-sm text-primary-foreground">{isZh ? "保存备注" : "Save note"}</Text>
          </Button>
          <Button
            disabled={saving() || notes().length === 0}
            onPress={() => { void clearNotes(); }}
            class="rounded-(--radius) border border-border px-3 py-1.5"
          >
            <Text class="text-sm text-foreground">{isZh ? "清空" : "Clear"}</Text>
          </Button>
        </View>
      </View>

      <If when={status()}>
        <Text class="text-xs text-destructive">{status()}</Text>
      </If>

      <Each of={notes()} key={(item) => item.id}>
        {(item) => (
          <View class="gap-1 rounded-(--radius) border border-border bg-card p-3">
            <Text class="text-sm font-semibold text-foreground">{item().title}</Text>
            <If when={item().body}>
              <Text class="text-xs text-muted-foreground">{item().body}</Text>
            </If>
          </View>
        )}
      </Each>
    </Scroll>
  );
}

void hydrate();
mount(() => <MagpieOverview />);
