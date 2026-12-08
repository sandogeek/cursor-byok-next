import { Text, View, type JSX } from "nsh";

/**
 * A horizontal key/control row for grouped inspector cards: fixed-width label
 * on the start edge, control filling the remainder, and a hairline divider on
 * rows after the first.
 */
export function InspectorRow(props: {
  label: string;
  first?: boolean;
  align?: "center" | "start";
  children?: JSX.Element;
}) {
  const start = () => props.align === "start";
  return (
    <View
      class={`min-h-12 flex-row gap-4 py-2.5 ${start() ? "items-start" : "items-center"} ${
        props.first ? "" : "border-t border-border/50"
      }`}
    >
      <Text class={`w-28 shrink-0 text-xs text-muted-foreground ${start() ? "pt-1.5" : ""}`}>
        {props.label}
      </Text>
      <View class="min-w-0 flex-1">{props.children}</View>
    </View>
  );
}
