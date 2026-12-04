import { Text } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { colorMotion, controlMotion } from "./motion";

/**
 * A toggle chip: one candidate in a set the user picks any number from
 * (models fetched before saving a provider).
 *
 * Every chip keeps a hairline, so picking never changes the silhouette. The
 * picked chip is filled with `primary` and reads white — not the `card` fill a
 * secondary button uses, which disappears into the dialog's own `card` surface
 * in dark appearance, and leaves a tinted outline that is too faint to count
 * the picked subset at a glance in light appearance.
 */
export function Chip(props: {
  label: string;
  selected: boolean;
  disabled?: boolean;
  testID?: string;
  onPress: () => void;
}) {
  return (
    <BaseButton
      selected={props.selected}
      disabled={props.disabled}
      testID={props.testID}
      onPress={props.onPress}
      class={`min-h-8 min-w-0 shrink flex-row items-center justify-center rounded-(--radius) border px-3 ${controlMotion} ${colorMotion} active:scale-[0.97] focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 disabled:active:scale-100 ${
        props.selected
          ? "border-primary bg-primary hover:border-primary-hover active:bg-primary-active"
          : "border-border bg-transparent hover:border-input hover:bg-muted active:bg-accent"
      }`}
    >
      <Text
        class={`min-w-0 truncate text-xs ${
          props.selected ? "font-medium text-primary-foreground" : "text-muted-foreground"
        }`}
      >
        {props.label}
      </Text>
    </BaseButton>
  );
}