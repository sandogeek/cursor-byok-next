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
