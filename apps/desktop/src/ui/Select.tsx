import { Text, View, createMotion, effect, reduceMotion, signal } from "nsh";
import { Select, type SelectEntry, type SelectItem } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion, motion, playPopupItemStagger, popupEndingClass, popupMotion, popupStartingClass } from "./motion";
import { hostOverlayBindings } from "./overlay";

/**
 * One value from a short list. The trigger shares the app's control height and
 * horizontal inset so text in the trigger and in its dropdown aligns on one
 * spine, with a persistent open state and a checked indicator on the chosen row.
 *
 * Motion: a title wider than the field ping-pongs inside a clipped viewport
 * (`createMotion`, linear, hold at each end from `motion.marqueeHold`). Reduced
 * motion keeps the start of the title; the control's name still carries the
 * full value.
 */
export function SelectField(props: {
  /** The visible label above the field; without one the row's title names it. */
  label?: string;
  accessibilityLabel: string;
  testID?: string;
  value: string;
  items: SelectItem[];
  disabled?: boolean;
  /** Softens the trigger when the current choice represents an off / passthrough / unset state. */
  muted?: boolean;
  /** A tighter control height for dense settings rows; keeps sibling row controls aligned. */
  dense?: boolean;
  /** Fuses adjacent triggers into one segmented control bar (removes inner radius and double border). */
  joined?: "start" | "end";
  onChange: (value: string) => void;
}) {
  const title = () => props.items.find((item) => item.value === props.value)?.title ?? props.value;
  const overlay = hostOverlayBindings();
  const open = signal(false);
  const openTick = signal(0);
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

  const renderItem = (entry: SelectEntry) => {
    const index = props.items.findIndex((item) => item.value === entry.value);
    const reveal = createMotion();
    if (openTick() > 0 && index >= 0 && index < 8) {
      playPopupItemStagger(reveal, index);
    }
    const shapeClass = () =>
    props.joined === "start"
      ? "rounded-l-(--radius) rounded-r-none border"
      : props.joined === "end"
        ? "rounded-r-(--radius) rounded-l-none border border-l-0"
        : "rounded-(--radius) border";

  return (
      <View class="w-full min-w-0 flex-1 flex-row items-center justify-between gap-2.5" style={reveal.style}>
        <Text class="min-w-0 flex-1 truncate text-xs text-popover-foreground group-selected:font-medium group-selected:text-primary">
          {entry.title}
        </Text>
        <View class="size-4 shrink-0 items-center justify-center rounded-full bg-primary/15 opacity-0 scale-75 transition duration-120 ease-out motion-reduce:transition-none group-selected:opacity-100 group-selected:scale-100">
          <Icon name="check" size="xs" tone="primary" />
        </View>
      </View>
    );
  };

  const shapeClass = () =>
    props.joined === "start"
      ? "rounded-l-(--radius) rounded-r-none border"
      : props.joined === "end"
        ? "rounded-r-(--radius) rounded-l-none border border-l-0"
        : "rounded-(--radius) border";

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
        cover={false}
        offset={6}
        margin={8}
        onOpenChange={({ open: next }) => {
          open.set(next);
          if (next) openTick.update((n) => n + 1);
        }}
        onOpen={overlay.onOpen}
        onClose={overlay.onClose}
        onChange={({ value }) => props.onChange(value ?? "")}
        trigger={
          <View
            class={`group ${props.dense ? "min-h-7 py-0" : "min-h-8"} w-full min-w-0 flex-row items-center gap-2 overflow-hidden ${shapeClass()} pl-3 pr-1.5 text-foreground shadow-sm ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring ${
              props.disabled
                ? "border-border/70 bg-muted/40 opacity-50"
                : open()
                  ? "border-primary/70 bg-control-hover ring-2 ring-primary/20"
                  : props.muted
                    ? "border-control-border/75 bg-background/45 hover:border-control-border-hover hover:bg-control-hover active:bg-control-active"
                    : "border-control-border bg-control hover:border-control-border-hover hover:bg-control-hover active:bg-control-active"
            }`}
          >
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
                <Text
                  class={`whitespace-nowrap text-xs ${
                    props.muted && !open() ? "font-normal text-muted-foreground" : "font-medium text-foreground"
                  }`}
                >
                  {title()}
                </Text>
              </View>
            </View>
            <View
              class={`size-5 shrink-0 items-center justify-center rounded-sm ${colorMotion} ${
                open() ? "bg-primary/15" : "bg-muted/55 group-hover:bg-muted/85"
              }`}
            >
              <View
                class={`transition-transform duration-180 ease-soft motion-reduce:transition-none ${
                  open() ? "rotate-180" : "rotate-0"
                }`}
              >
                <Icon name="chevronDown" size="xs" tone={open() ? "primary" : "muted"} />
              </View>
            </View>
          </View>
        }
        popupClass={`origin-top-left rounded-(--radius-lg) border border-popover-border bg-popover p-1 shadow-lg ${popupMotion}`}
        popupStartingClass={popupStartingClass}
        popupEndingClass={popupEndingClass}
        backdropClass="bg-black/40"
        listClass="max-h-72 gap-0.5"
        itemClass={`group ${props.dense ? "min-h-7 py-1" : "min-h-8 py-1.5"} w-full flex-col items-stretch justify-center rounded-(--radius) pl-2 pr-1.5 text-popover-foreground ${colorMotion} focus:bg-muted/85 selected:bg-primary/12 selected:focus:bg-primary/18 disabled:opacity-45`}
        groupClass="px-2 pb-1 pt-2 text-xs font-medium text-muted-foreground"
        renderItem={renderItem}
      />
    </View>
  );
}
