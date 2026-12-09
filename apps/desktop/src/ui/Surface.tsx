import { createMotion, Text, View, type JSX } from "nsh";
import { Tab as BaseTab } from "nsh/base";
import { Icon, type IconName } from "./Icon";
import { colorMotion, createSectionReveal } from "./motion";

export function Surface(props: { children?: JSX.Element; class?: string; variant?: "card" | "sidebar" }) {
  return (
    <View class={`${props.variant === "sidebar" ? "border-r border-sidebar-border bg-sidebar" : "rounded-(--radius-lg) border border-border/80 bg-card"} ${props.class ?? ""}`}>
      {props.children}
    </View>
  );
}

export function StatusBadge(props: { label: string; tone?: "neutral" | "success" | "warning" }) {
  return (
    <View class={`w-fit shrink-0 flex-row items-center justify-center rounded-full border px-2 py-0.5 ${colorMotion} ${props.tone === "success" ? "border-success/30 bg-success/10" : props.tone === "warning" ? "border-warning/30 bg-warning/10" : "border-border/70 bg-muted/60"}`}>
      <Text class={`whitespace-nowrap text-xs font-medium ${colorMotion} ${props.tone === "success" ? "text-success" : props.tone === "warning" ? "text-warning" : "text-muted-foreground"}`}>{props.label}</Text>
    </View>
  );
}

export function NotificationDot(props: { testID?: string; class?: string }) {
  const enter = createMotion({
    enter: {
      keyframes: [{ opacity: 0, scale: 0.6 }, { opacity: 1, scale: 1 }],
      duration: 180,
      easing: "easeOut",
    },
  });
  return (
    <View
      testID={props.testID}
      style={enter.style}
      class={`size-2 shrink-0 rounded-full bg-badge-dot ${props.class ?? ""}`}
    />
  );
}

/** Smoothly reveals an async result or tab panel on mount; respects reduced motion. */
export function SectionReveal(props: { children?: JSX.Element; class?: string }) {
  const reveal = createSectionReveal();
  return (
    <View class={props.class} style={reveal.style}>
      {props.children}
    </View>
  );
}

export function NavigationItem(props: {
  label: string;
  accessibilityLabel?: string;
  testID?: string;
  icon: IconName;
  selected?: boolean;
  disabled?: boolean;
  badge?: JSX.Element;
  onPress?: () => void;
}) {
  return (
    <BaseTab
      selected={props.selected}
      disabled={props.disabled}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      onPress={props.onPress}
      class={`min-h-9 flex-row items-center gap-2 rounded-(--radius) px-2.5 text-sidebar-foreground ${colorMotion} hover:bg-sidebar-accent/60 active:bg-sidebar-accent selected:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40`}
    >
      <View class="h-5 w-5 items-center justify-center">
        <Icon name={props.icon} tone={props.selected ? "sidebarActive" : "sidebar"} />
      </View>
      <Text class="flex-1 text-sm">{props.label}</Text>
      {props.badge}
    </BaseTab>
  );
}

export function NavigationGroup(props: { label: string }) {
  return <Text class="px-2.5 pb-1 pt-3 text-xs text-muted-foreground">{props.label}</Text>;
}
