import { defineProviderPlugin } from "cursor-byok-next:plugin";
import { magpieProvider } from "./provider.ts";
import { magpieConnect, presentGateway, RESOURCE_TYPE } from "./resources.ts";

const NOTES_FILE = "state/notes.json";

type WorkspaceNote = {
  id: string;
  title: string;
  body: string;
};

async function loadNotes(readText: (path: string) => Promise<string>, exists: (path: string) => Promise<boolean>): Promise<WorkspaceNote[]> {
  if (!(await exists(NOTES_FILE))) return [];
  const raw = await readText(NOTES_FILE);
  const parsed = JSON.parse(raw);
  return Array.isArray(parsed) ? parsed : [];
}

export default defineProviderPlugin({
  providers: [magpieProvider],
  resources: [{
    type: RESOURCE_TYPE,
    displayName: { "en-US": "Gateways", "zh-CN": "网关" },
    add: [magpieConnect],
    present: presentGateway,
  }],
  methods: {
    "notes.list": async (_params, context) => {
      const notes = await loadNotes(context.fs.readText, context.fs.exists);
      return { notes };
    },
    "notes.save": async (params, context) => {
      const title = typeof params.title === "string" ? params.title.trim() : "";
      const body = typeof params.body === "string" ? params.body.trim() : "";
      const current = await loadNotes(context.fs.readText, context.fs.exists);
      const next: WorkspaceNote[] = [
        { id: `note-${Date.now()}-${current.length + 1}`, title, body },
        ...current,
      ];
      await context.fs.writeText(NOTES_FILE, JSON.stringify(next, null, 2));
      await context.view.emit("notes.changed", { notes: next });
      return { notes: next };
    },
    "notes.clear": async (_params, context) => {
      const empty: WorkspaceNote[] = [];
      await context.fs.writeText(NOTES_FILE, "[]");
      await context.view.emit("notes.changed", { notes: empty });
      return { notes: empty };
    },
  },
});
