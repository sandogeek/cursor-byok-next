import { Text, View, type JSX } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion, controlMotion } from "./motion";

/**
 * A big-rounded toggle chip, shared by the add form's fetched candidates and
 * the provider page's model catalog. It reads only its label and an optional
 * trailing set of badges; picking changes the outline, fill and leading check,
 * never the silhouette. The check's slot is reserved whether or not it shows,
 * so picking never widens the chip.
 */
export function Chip(props: {
  label: string;
  selected: boolean;
  disabled?: boolean;
  /** A switched-off model, drawn faded like the provider page's disabled rows. */
  faded?: boolean;
  /** Keep the label medium-weight even when not selected. */
  strong?: boolean;
  testID?: string;
  accessibilityLabel?: string;
  /** Badges that follow the label (protocol, context, image, draft, test…). */
  children?: JSX.Element;
  onPress: () => void;
}) {
  const tone = () =>
    props.selected
      ? "border-primary/40 bg-primary/10 text-primary"
      : props.faded
        ? "border-border/70 bg-transparent text-muted-foreground opacity-70"
        : "border-border bg-transparent text-muted-foreground hover:border-input hover:bg-muted active:bg-accent";
  return (
    <BaseButton
      selected={props.selected}
      disabled={props.disabled}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      onPress={props.onPress}
      class={`min-h-8 min-w-0 max-w-full shrink flex-row items-center justify-center gap-1.5 rounded-full border px-2.5 py-1 ${controlMotion} ${colorMotion} active:scale-[0.97] focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 disabled:active:scale-100 ${tone()}`}
    >
      <View class="size-3 shrink-0 items-center justify-center">
        <If when={props.selected}>
          <Icon name="check" size="xs" tone="primary" />
        </If>
      </View>
      <Text
        class={`min-w-0 truncate text-xs ${
          props.strong || props.selected ? "font-medium" : ""
        } ${props.selected ? "text-primary" : ""}`}
      >
        {props.label}
      </Text>
      {props.children}
    </BaseButton>
  );
}