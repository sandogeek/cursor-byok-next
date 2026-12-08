import { Text, View, type JSX } from "nsh";
import { Button as BaseButton, Collapsible } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion } from "./motion";

/**
 * One settings section: a muted label above a solid card. The label shares the
 * card's content inset, so the heading and the rows sit on one left spine
 * instead of in separate boxes. The header line keeps the section's own state
 * (the bound port, a count, a version badge) on the trailing edge so it does not
 * become another paragraph.
 */
export function SettingGroup(props: {
  label: string;
  /** Section-wide state shown on the header line, e.g. "Now: not bound". */
  detail?: string;
  trailing?: JSX.Element;
  children?: JSX.Element;
}) {
  return (
    <View class="gap-2">
      <View class="flex-row items-center justify-between gap-3 px-4">
        <Text role="header" class="min-w-0 flex-1 text-xs font-medium text-muted-foreground">{props.label}</Text>
        <If when={props.detail}>
          <Text class="shrink-0 text-xs text-muted-foreground">{props.detail}</Text>
        </If>
        {props.trailing}
      </View>
      <View class="rounded-(--radius-lg) bg-card px-4">{props.children}</View>
    </View>
  );
}

/**
 * One row inside a section: what it changes on the start, its explanation under
 * it, and the control at the end. Rows are separated by their own padding rather
 * than by dividers, so a group reads as one surface. The control owns its own
 * height, so rows with a switch, a button and a field still share one baseline.
 *
 * `status` is the row's own outcome — a saved notice, a validation or approval
 * problem. It stays under the explanation so it cannot drift from its row.
 */
export function SettingRow(props: {
  title: string;
  description?: string;
  /** Extra classes for the explanation, e.g. monospace for a path. */
  descriptionClass?: string;
  status?: string;
  statusTone?: "muted" | "warning" | "destructive";
  children?: JSX.Element;
}) {
  const tone = () =>
    props.statusTone === "warning" ? "text-warning"
      : props.statusTone === "destructive" ? "text-destructive"
        : "text-muted-foreground";
  return (
    <View class="min-h-12 flex-row items-center justify-between gap-4 py-2.5">
      <View class="min-w-0 flex-1 gap-1">
        <Text class="text-sm text-foreground">{props.title}</Text>
        <If when={props.description}>
          <Text class={`text-xs text-muted-foreground ${props.descriptionClass ?? ""}`}>{props.description}</Text>
        </If>
        <If when={props.status}>
          <Text role={props.statusTone === "muted" ? undefined : "alert"} class={`text-xs ${tone()}`}>{props.status}</Text>
        </If>
      </View>
      <View class="shrink-0 flex-row items-center gap-2">{props.children}</View>
    </View>
  );
}

/**
 * A collapsible sub-section inside a `SettingGroup` card for less-frequent
 * options. Keeps the card spine aligned while giving the trigger a full-row
 * hover/pressed wash and a native critically-damped height reveal.
 */
export function SettingDisclosure(props: {
  title: string;
  summary?: string;
  open: boolean;
  testID?: string;
  accessibilityLabel?: string;
  onToggle: () => void;
  children?: JSX.Element;
}) {
  return (
    <View class="border-t border-border/60">
      <Collapsible
        open={props.open}
        reveal
        content={<View class="pb-1">{props.children}</View>}
      >
        <View class="py-1">
          <BaseButton
            expanded={props.open}
            testID={props.testID}
            accessibilityLabel={props.accessibilityLabel ?? props.title}
            onPress={props.onToggle}
            class={`group -mx-2 min-h-9 flex-row items-center justify-between gap-3 rounded-(--radius) px-2 py-1.5 text-muted-foreground ${colorMotion} hover:bg-muted/70 hover:text-foreground active:bg-accent focus-visible:ring-2 focus-visible:ring-ring`}
          >
            <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
              <View
                class={`shrink-0 transition-transform duration-180 ease-soft motion-reduce:transition-none ${
                  props.open ? "rotate-90" : "rotate-0"
                }`}
              >
                <Icon name="chevronRight" size="xs" tone="muted" />
              </View>
              <Text
                class={`text-xs font-medium ${
                  props.open ? "text-foreground" : "text-muted-foreground group-hover:text-foreground"
                }`}
              >
                {props.title}
              </Text>
            </View>
            <If when={props.summary}>
              <Text class="min-w-0 truncate text-xs text-muted-foreground">{props.summary}</Text>
            </If>
          </BaseButton>
        </View>
      </Collapsible>
    </View>
  );
}