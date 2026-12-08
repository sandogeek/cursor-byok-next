import { Text, View, type JSX } from "nsh";

/**
 * Magpie-style editor row: a right-aligned muted name, then the control.
 * Multi-line controls (protocol chips + URL + detect) sit at the top so the
 * name lines up with the first field, not the block's middle.
 */
export function FormRow(props: {
  label: string;
  children?: JSX.Element;
}) {
  return (
    <View class="flex-row items-start gap-3.5">
      <Text class="w-28 shrink-0 pt-1.5 text-right text-xs text-muted-foreground">
        {props.label}
      </Text>
      <View class="min-w-0 flex-1 gap-2">{props.children}</View>
    </View>
  );
}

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
