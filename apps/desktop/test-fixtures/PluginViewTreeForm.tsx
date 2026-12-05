import { host, mount, signal, View } from "nsh";
import { currentWindow } from "nsh/desktop";
import { restoreLocale } from "../src/screens/Language";
import { type ViewNode } from "../src/ui/pluginViewProtocol";
import { PluginViewTree } from "../src/ui/PluginViewTree";

const tree = signal<ViewNode | null>(null);

host.on("tree.render", (next: unknown) => {
  tree.set(next as ViewNode | null);
});

function TestFormHost() {
  currentWindow().focus();
  return (
    <View class="flex-1 p-4">
      <PluginViewTree
        tree={() => tree()}
        onEvent={(nodeId, handlerId, data) => {
          void host.call("plugins.dispatchViewEvent", {
            sessionId: "test-session",
            rev: 1,
            nodeId,
            handlerId,
            dataJson: JSON.stringify(data ?? {}),
          });
        }}
      />
    </View>
  );
}

void restoreLocale().then(() => {
  mount(() => <TestFormHost />);
});
