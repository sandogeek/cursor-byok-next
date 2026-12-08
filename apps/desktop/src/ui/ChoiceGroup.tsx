import { effect, LayoutAnimation, reduceMotion, signal, Text, View } from "nsh";
import { Radio, RadioGroup } from "nsh/base";
import { colorMotion, motion } from "./motion";

interface Frame {
  x: number;
  y: number;
  width: number;
  height: number;
}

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
  const frames = new Map<string, Frame>();
  const indicator = signal<Frame | null>(null);
  const syncIndicator = (animate: boolean) => {
    const next = frames.get(props.value);
    if (!next) return;
    const prev = indicator();
    if (
      prev &&
      prev.x === next.x &&
      prev.y === next.y &&
      prev.width === next.width &&
      prev.height === next.height
    ) {
      return;
    }
    if (animate && prev && !reduceMotion()) {
      LayoutAnimation.configureNext({
        duration: motion.slideDuration,
        update: { type: "easeInEaseOut" },
      });
    }
    indicator.set(next);
  };
  effect(() => {
    void props.value;
    syncIndicator(true);
  });

  return (
    <RadioGroup
      accessibilityLabel={props.label}
      class="w-fit max-w-full rounded-(--radius-inset) border border-border bg-segment-track p-0.5"
    >
      <View class="relative flex-row flex-wrap gap-0.5">
        <If when={indicator()}>
          {(frame) => (
            <View
              class="absolute rounded-(--radius) border border-segment-selected-border bg-segment-selected shadow-sm"
              style={{
                pointerEvents: "none",
                left: frame().x,
                top: frame().y,
                width: frame().width,
                height: frame().height,
              }}
            />
          )}
        </If>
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
                onLayout={({ bounds }) => {
                  frames.set(option().value, {
                    x: bounds.origin.x,
                    y: bounds.origin.y,
                    width: bounds.size.width,
                    height: bounds.size.height,
                  });
                  if (props.value === option().value) {
                    syncIndicator(false);
                  }
                }}
                class={`min-h-7 shrink-0 flex-row items-center justify-center rounded-(--radius) border px-2.5 ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring ${
                  selected()
                    ? indicator()
                      ? "border-transparent"
                      : "border-segment-selected-border bg-segment-selected shadow-sm"
                    : props.disabled
                      ? "border-transparent"
                      : "border-transparent hover:bg-segment-hover active:bg-segment-selected/70"
                } disabled:opacity-45`}
              >
                <Text class={`text-xs ${colorMotion} ${selected() ? "font-medium text-segment-selected-foreground" : "text-muted-foreground"}`}>{option().title}</Text>
              </Radio>
            );
          }}
        </Each>
      </View>
    </RadioGroup>
  );
}