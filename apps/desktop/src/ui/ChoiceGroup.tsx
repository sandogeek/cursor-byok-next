import { Text } from "nsh";
import { Radio, RadioGroup } from "nsh/base";
import { colorMotion } from "./motion";

/**
 * A segmented choice: one control, one silhouette, and one selection fill.
 * For a short set whose options stay visible.
 *
 * Uses dedicated `segment-*` tokens rather than `muted` + `card`: in dark
 * appearance `muted` sits lighter than `card`, so a `bg-card` pill on a
 * `bg-muted` track inverts and disappears against cards and dialogs.
 */
export function ChoiceGroup(props: {
  label: string;
  value: string;
  options: { value: string; title: string; testID?: string }[];
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  return (
    <RadioGroup
      accessibilityLabel={props.label}
      class="flex-row flex-wrap gap-0.5 rounded-(--radius) border border-input bg-segment-track p-0.5"
    >
      <Each of={props.options} key={(option) => option.value}>
        {(option) => {
          const selected = () => props.value === option().value;
          return (
            <Radio
              checked={selected()}
              disabled={props.disabled}
              testID={option().testID}
              accessibilityLabel={option().title}
              onChange={() => props.onChange(option().value)}
              class={`min-h-7 shrink-0 flex-row items-center justify-center rounded-sm border px-2.5 ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring ${selected()
                  ? "border-segment-selected-border bg-segment-selected shadow-sm"
                  : props.disabled
                    ? "border-transparent"
                    : "border-transparent hover:bg-segment-hover active:bg-segment-selected/70"
                } disabled:opacity-45`}
            >
              <Text class={`text-xs ${selected() ? "font-medium text-segment-selected-foreground" : "text-muted-foreground"}`}>{option().title}</Text>
            </Radio>
          );
        }}
      </Each>
    </RadioGroup>
  );
}