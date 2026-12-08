import { Text, View, createMotion, effect, reduceMotion, signal } from "nsh";
import { Select, type SelectItem } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion, motion, popupEndingClass, popupMotion, popupStartingClass } from "./motion";
import { hostOverlayBindings } from "./overlay";

/**
 * One value from a short list. The trigger is a field: it shares the input
 * border, height and inset so a form's text fields and selects line up.
 *
 * Motion: a title wider than the field ping-pongs inside a clipped viewport
 * (`createMotion`, linear, hold at each end from `motion.marqueeHold`). Reduced
 * motion keeps the start of the title; the control's name still carries the
 * full value. Hover is only the field's wash.
 */
export function SelectField(props: {
  /** The visible label above the field; without one the row's title names it. */
  label?: string;
  accessibilityLabel: string;
  testID?: string;
  value: string;
  items: SelectItem[];
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  const title = () => props.items.find((item) => item.value === props.value)?.title ?? props.value;
  const overlay = hostOverlayBindings();
  const open = signal(false);
  const marquee = createMotion();
  let viewportWidth = 0;
  let runWidth = 0;
  let playingHidden = 0;
  let shownTitle = "";
  const syncMarquee = () => {
    const hidden = Math.round(runWidth - viewportWidth);
    if (hidden < 1 || reduceMotion()) {
      if (playingHidden !== 0) {
        playingHidden = 0;
        marquee.reset();
      }
      return;
    }
    if (hidden === playingHidden) return;
    playingHidden = hidden;
    const slide = (hidden / motion.marqueeSpeed) * 1000;
    const duration = motion.marqueeHold * 2 + slide;
    const hold = motion.marqueeHold / duration;
    void marquee.play({
      duration,
      easing: "linear",
      iterations: "infinite",
      direction: "alternate",
      keyframes: {
        translateX: [
          { offset: 0, value: 0, easing: "linear" },
          { offset: hold, value: 0, easing: "linear" },
          { offset: 1 - hold, value: -hidden, easing: "linear" },
          { offset: 1, value: -hidden },
        ],
      },
    });
  };
  effect(() => {
    const shown = title();
    if (shown === shownTitle) return;
    shownTitle = shown;
    playingHidden = 0;
    marquee.reset();
  });
  effect(() => {
    void reduceMotion();
    syncMarquee();
  });
  return (
    <View class="min-w-0 w-full gap-1.5">
      <If when={props.label}>
        <Text class="text-xs text-muted-foreground">{props.label}</Text>
      </If>
      <Select
        class="min-w-0 w-full"
        items={props.items}
        value={props.value}
        disabled={props.disabled}
        accessibilityLabel={props.accessibilityLabel}
        testID={props.testID}
        onOpen={() => {
          open.set(true);
          overlay.onOpen();
        }}
        onClose={() => {
          open.set(false);
          overlay.onClose();
        }}
        onChange={({ value }) => props.onChange(value ?? "")}
        trigger={
          <View class={`min-h-8 w-full min-w-0 flex-row items-center gap-2 overflow-hidden rounded-(--radius) border border-input bg-background px-2.5 text-foreground ${colorMotion} hover:bg-muted active:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring`}>
            <View
              class="min-w-0 flex-1 overflow-hidden"
              onLayout={({ bounds }) => {
                viewportWidth = bounds.size.width;
                syncMarquee();
              }}
            >
              <View
                class="w-fit flex-row"
                style={{ transform: marquee.transform }}
                onLayout={({ bounds }) => {
                  runWidth = bounds.size.width;
                  syncMarquee();
                }}
              >
                <Text class="whitespace-nowrap text-sm">{title()}</Text>
              </View>
            </View>
            <View
              class={`shrink-0 transition-transform duration-180 ease-soft motion-reduce:transition-none ${
                open() ? "rotate-180" : "rotate-0"
              }`}
            >
              <Icon name="chevronDown" size="sm" tone="muted" />
            </View>
          </View>
        }
        popupClass={`min-w-40 rounded-(--radius) border border-border bg-popover p-1 shadow-lg ${popupMotion}`}
        popupStartingClass={popupStartingClass}
        popupEndingClass={popupEndingClass}
        itemClass={`rounded-(--radius) px-2.5 py-1.5 text-sm text-popover-foreground ${colorMotion} focus:bg-muted selected:text-primary`}
      />
    </View>
  );
}
