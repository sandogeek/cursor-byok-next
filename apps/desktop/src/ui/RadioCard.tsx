import { platform, Text, View, type JSX } from "nsh";
import { Radio, RadioGroup } from "nsh/base";
import { colorMotion } from "./motion";

/**
 * Container for mutually exclusive `RadioCard` options, providing `radiogroup`
 * accessibility semantics and roving arrow-key navigation.
 */
export function RadioCardGroup(props: {
  label: string;
  children?: JSX.Element;
}) {
  return (
    <RadioGroup accessibilityLabel={props.label} class="gap-2.5">
      {props.children}
    </RadioGroup>
  );
}

/**
 * A single-select option card with a leading radio indicator and an optional
 * `renderDetails` slot rendered outside `<Radio>` so nested form fields do
 * not interfere with radio key handling.
 */
export function RadioCard(props: {
  title: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  testID?: string;
  onSelect: () => void;
  renderDetails?: () => JSX.Element;
}) {
  const showTerminalMark = platform.idiom === "terminal";
  return (
    <View
      class={`rounded-(--radius-lg) border ${colorMotion} ${props.checked ? "border-primary/50 bg-primary/5" : "border-border bg-card"}`}
    >
      <Radio
        checked={props.checked}
        disabled={props.disabled}
        testID={props.testID}
        accessibilityLabel={props.title}
        onChange={({ checked }) => {
          if (checked) props.onSelect();
        }}
        class={`group flex-row items-start gap-3 rounded-(--radius-lg) px-3.5 py-3 ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 ${props.checked || props.disabled ? "" : "hover:bg-muted/60 active:bg-muted"}`}
      >
        <If when={!showTerminalMark}>
          <View
            accessibilityElementsHidden
            importantForAccessibility="no"
            class={`mt-0.5 size-4 shrink-0 items-center justify-center rounded-full border-2 ${colorMotion} ${props.checked ? "border-primary bg-primary" : "border-input bg-transparent group-hover:border-muted-foreground"}`}
          >
            <View
              class={`size-1.5 rounded-full bg-primary-foreground transition-transform duration-180 ease-soft motion-reduce:transition-none ${props.checked ? "scale-100 opacity-100" : "scale-0 opacity-0"}`}
            />
          </View>
        </If>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text
            class={`text-sm ${props.checked ? "font-medium text-foreground" : "text-foreground"}`}
          >
            {props.title}
          </Text>
          <If when={props.description}>
            <Text class="text-xs text-muted-foreground">{props.description}</Text>
          </If>
        </View>
      </Radio>
      <If when={props.checked && Boolean(props.renderDetails)}>
        <View class="border-t border-border/60 px-3.5 pb-3.5 pt-3">
          {props.renderDetails?.()}
        </View>
      </If>
    </View>
  );
}
