import { createMotion, Text, View, type JSX } from "nsh";
import { Button as BaseButton, Collapsible } from "nsh/base";
import { Icon, type IconName } from "./Icon";
import { headingWeightClass } from "./fonts";
import { colorMotion, playSectionStagger } from "./motion";

/**
 * One settings section: a crisp header row (optional icon, section label, and
 * trailing state/badge) above a bordered card surface. The label shares the
 * card's horizontal content spine so headings and rows align cleanly.
 */
export function SettingGroup(props: {
  label: string;
  /** Optional Lucide icon anchoring the section header. */
  icon?: IconName;
  /** Section-wide state shown on the header line, e.g. "Now: not bound". */
  detail?: string;
  /** Optional zero-based section index for a staggered mount entrance. */
  staggerIndex?: number;
  trailing?: JSX.Element;
  children?: JSX.Element;
}) {
  const sectionMotion = props.staggerIndex !== undefined ? createMotion() : null;
  if (sectionMotion && props.staggerIndex !== undefined) {
    playSectionStagger(sectionMotion, props.staggerIndex);
  }
  return (
    <View class="gap-2" style={sectionMotion?.style}>
      <View class="flex-row items-center justify-between gap-3 px-1">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <If when={props.icon}>
            {(icon) => (
              <View class="size-5 shrink-0 items-center justify-center rounded-sm bg-muted/70">
                <Icon name={icon()} size="xs" tone="muted" />
              </View>
            )}
          </If>
          <Text role="header" class={`min-w-0 truncate text-xs text-muted-foreground ${headingWeightClass()}`}>
            {props.label}
          </Text>
        </View>
        <View class="shrink-0 flex-row items-center gap-2">
          <If when={props.detail}>
            <Text class="shrink-0 text-xs tabular-nums text-muted-foreground">{props.detail}</Text>
          </If>
          {props.trailing}
        </View>
      </View>
      <View class="rounded-(--radius-lg) border border-border/80 bg-card px-5">
        {props.children}
      </View>
    </View>
  );
}

export type SettingIndicator = "active" | "warning" | "off";

/**
 * One row inside a `SettingGroup` card: title + optional status dot + muted
 * explanation on the start, and the interactive control on the trailing lane.
 * Pass `divided` on rows after the first inside a multi-row card to draw a
 * subtle hairline separator.
 */
export function SettingRow(props: {
  title: string;
  description?: string;
  /** Extra classes for the explanation, e.g. monospace for a path. */
  descriptionClass?: string;
  /** Optional subtle status dot beside the title for active/local/warning modes. */
  indicator?: SettingIndicator;
  /** Optional hairline top divider for subsequent rows in a multi-row card. */
  divided?: boolean;
  status?: string;
  statusTone?: "muted" | "warning" | "destructive";
  children?: JSX.Element;
}) {
  const tone = () =>
    props.statusTone === "warning" ? "text-warning"
      : props.statusTone === "destructive" ? "text-destructive"
        : "text-muted-foreground";
  const indicatorClass = () =>
    props.indicator === "active"
      ? "bg-success"
      : props.indicator === "warning"
        ? "bg-warning"
        : "bg-muted-foreground/35";
  return (
    <View
      class={`min-h-12 flex-row items-center justify-between gap-6 py-2.5 ${
        props.divided ? "border-t border-border/55" : ""
      }`}
    >
      <View class="min-w-0 flex-1 gap-1">
        <View class="flex-row items-center gap-2">
          <Text class="min-w-0 text-sm font-medium text-foreground">{props.title}</Text>
          <If when={props.indicator !== undefined}>
            <View class={`size-1.5 shrink-0 rounded-full ${colorMotion} ${indicatorClass()}`} />
          </If>
        </View>
        <If when={props.description}>
          <Text class={`text-xs leading-relaxed text-muted-foreground ${props.descriptionClass ?? ""}`}>
            {props.description}
          </Text>
        </If>
        <If when={props.status}>
          <Text role={props.statusTone === "muted" ? undefined : "alert"} class={`text-xs ${tone()}`}>
            {props.status}
          </Text>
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
    <View class="border-t border-border/55">
      <Collapsible
        open={props.open}
        reveal
        content={<View class="pb-1">{props.children}</View>}
      >
        <View class="py-1.5">
          <BaseButton
            expanded={props.open}
            testID={props.testID}
            accessibilityLabel={props.accessibilityLabel ?? props.title}
            onPress={props.onToggle}
            class={`group -mx-2.5 min-h-9 flex-row items-center justify-between gap-3 rounded-(--radius) px-2.5 py-1.5 text-muted-foreground ${colorMotion} hover:bg-muted/70 hover:text-foreground active:bg-accent focus-visible:ring-2 focus-visible:ring-ring`}
          >
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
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
