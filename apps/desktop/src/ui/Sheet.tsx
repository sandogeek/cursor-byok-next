import { cleanup, effect, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Sheet as BaseSheet } from "nsh/base";
import { Button } from "./Button";
import { beginHostOverlay } from "./overlay";

/**
 * A side panel for supplementary work that needs more room than a dialog:
 * an account list, a catalog, a settings form. Desktop only; a phone would
 * show the same content as a full page instead.
 */
export function Sheet(props: {
  open: boolean;
  title: string;
  description?: string;
  children?: JSX.Element;
  onClose: () => void;
}) {
  effect(() => {
    if (!props.open) return;
    const end = beginHostOverlay();
    cleanup(end);
  });
  return (
    <BaseSheet
      open={props.open}
      side="right"
      closeOnSwipe={false}
      accessibilityLabel={props.title}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      backdropClass="bg-scrim"
      // No padding here: the section under the header is usually a Scroll, and a
      // scroll view must reach the panel's trailing edge for its bar to sit
      // there. Callers pad their content instead of the scroll view.
      popupClass="w-[440px] max-w-[92%] gap-0 border-l border-border bg-popover shadow-lg"
    >
      <View class="flex-row items-start justify-between gap-3 px-5 pt-5 pb-4">
        <View class="min-w-0 flex-1 gap-1">
          <Text role="header" class="text-lg font-semibold text-popover-foreground">{props.title}</Text>
          <If when={props.description}>
            <Text class="text-sm text-muted-foreground">{props.description}</Text>
          </If>
        </View>
        <Button variant="ghost" label="✕" accessibilityLabel={t("common.close")} onPress={props.onClose} />
      </View>
      {props.children}
    </BaseSheet>
  );
}