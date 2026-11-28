import { useEffect, useState } from "react";
import {
  Button,
  Input,
  List,
  ListItem,
  Stack,
  Text,
  createRoot,
  plugin,
  useHostParams,
} from "@cursor-byok/plugin-ui";

interface GatewayNote {
  id: string;
  title: string;
  body: string;
}

interface NotesChangedPayload {
  notes?: GatewayNote[];
}

function MagpieOverview() {
  const hostParams = useHostParams();
  const isZh = (hostParams.locale ?? "").toLowerCase().startsWith("zh");

  const [notes, setNotes] = useState<GatewayNote[]>([]);
  const [titleDraft, setTitleDraft] = useState("");
  const [bodyDraft, setBodyDraft] = useState("");
  const [status, setStatus] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let active = true;
    const queued: Array<{ seq: number; notes?: GatewayNote[] }> = [];
    let hydratedSeq: number | null = null;

    const unsubscribe = plugin.on("notes.changed", (frame) => {
      const payload = frame.payload as NotesChangedPayload | null | undefined;
      if (hydratedSeq === null) {
        queued.push({ seq: frame.seq, notes: payload?.notes });
        return;
      }
      if (frame.seq > hydratedSeq && Array.isArray(payload?.notes)) {
        hydratedSeq = frame.seq;
        setNotes(payload.notes);
      }
    });

    void (async () => {
      try {
        await plugin.sub(["notes.changed"]);
        const reply = await plugin.callWithSeq<{ notes: GatewayNote[] }>("notes.list", {});
        if (!active) return;
        let latestSeq = reply.seq ?? 0;
        let current = reply.result?.notes ?? [];
        for (const item of queued) {
          if (item.seq > latestSeq && Array.isArray(item.notes)) {
            latestSeq = item.seq;
            current = item.notes;
          }
        }
        hydratedSeq = latestSeq;
        setNotes(current);
      } catch (error) {
        if (active) {
          setStatus(error instanceof Error ? error.message : String(error));
        }
      }
    })();

    return () => {
      active = false;
      unsubscribe();
    };
  }, []);

  async function addNote() {
    const title = titleDraft.trim();
    if (!title || saving) return;
    setSaving(true);
    setStatus("");
    try {
      await plugin.call("notes.save", { title, body: bodyDraft.trim() });
      setTitleDraft("");
      setBodyDraft("");
    } catch (error) {
      setStatus(error instanceof Error ? error.message : String(error));
    } finally {
      setSaving(false);
    }
  }

  async function clearNotes() {
    if (saving) return;
    setSaving(true);
    setStatus("");
    try {
      await plugin.call("notes.clear", {});
    } catch (error) {
      setStatus(error instanceof Error ? error.message : String(error));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Stack gap="md">
      <Stack surface="card" padding="md" gap="xs">
        <Text variant="title" role="header">
          {isZh ? "Magpie 工作区备注" : "Magpie Workspace Notes"}
        </Text>
        <Text variant="caption" tone="muted">
          {isZh
            ? "保存在插件沙箱文件系统（context.fs）中，并通过声明式协议同步。"
            : "Stored in the isolated plugin filesystem (context.fs) and synced over the declarative UI bridge."}
        </Text>
      </Stack>

      <Stack surface="card" padding="md" gap="sm">
        <Input
          value={titleDraft}
          placeholder={isZh ? "标题（例如：主网关维护窗口）" : "Title (e.g. Primary gateway note)"}
          onChange={setTitleDraft}
        />
        <Input
          value={bodyDraft}
          placeholder={isZh ? "备注详情（可选）" : "Details (optional)"}
          onChange={setBodyDraft}
        />
        <Stack direction="row" gap="sm">
          <Button
            variant="primary"
            label={isZh ? "保存备注" : "Save note"}
            disabled={saving || !titleDraft.trim()}
            loading={saving}
            onPress={() => {
              void addNote();
            }}
          />
          <Button
            variant="secondary"
            label={isZh ? "清空" : "Clear"}
            disabled={saving || notes.length === 0}
            onPress={() => {
              void clearNotes();
            }}
          />
        </Stack>
      </Stack>

      {status ? (
        <Text variant="caption" tone="destructive" role="alert">
          {status}
        </Text>
      ) : null}

      <List emptyText={isZh ? "暂无备注" : "No notes yet"}>
        {notes.map((item) => (
          <ListItem
            key={item.id}
            title={item.title}
            subtitle={item.body || undefined}
          />
        ))}
      </List>
    </Stack>
  );
}

createRoot("overview").render(<MagpieOverview />);
