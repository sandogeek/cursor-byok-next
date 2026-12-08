import { Text } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion, controlMotion } from "./motion";

/**
 * A model group's heading, shared by the add form's fetched candidates and the
 * provider page's model catalog. The heading itself toggles the group: when
 * every member is on it clears them, otherwise it turns them all on.
 */
export function GroupHeading(props: {
  label: string;
  all: boolean;
  disabled?: boolean;
  accessibilityLabel?: string;
  testID?: string;
  onPress: () => void;
}) {
  return (
    <BaseButton
      accessibilityLabel={props.accessibilityLabel}
      testID={props.testID}
      disabled={props.disabled}
      onPress={props.onPress}
      class={`min-h-7 min-w-0 shrink self-start flex-row items-center gap-1 rounded-(--radius) px-1.5 ${controlMotion} ${colorMotion} hover:bg-muted hover:text-foreground active:bg-accent focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 ${
        props.all ? "text-primary" : "text-muted-foreground"
      }`}
    >
      <Text class="text-xs font-medium">{props.label}</Text>
      <If when={props.all}>
        <Icon name="check" size="xs" tone="primary" />
      </If>
    </BaseButton>
  );
}