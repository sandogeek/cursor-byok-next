import { computed, createMotion, effect, reduceMotion, signal } from "nsh";
import { Progress as BaseProgress } from "nsh/base";

/**
 * A linear progress bar built on `nsh/base`'s `Progress`. Determinate values
 * transition smoothly on width; indeterminate bars slide a 1/3 segment across
 * the track and hold still when reduced motion is enabled.
 */
export function Progress(props: {
  value?: number;
  indeterminate?: boolean;
  tone?: "primary" | "success";
  accessibilityLabel?: string;
  testID?: string;
  class?: string;
}) {
  const trackWidth = signal(0);
  const slide = createMotion();
  const indeterminate = computed(() => Boolean(props.indeterminate));

  effect(() => {
    const width = trackWidth();
    if (!indeterminate() || width <= 0 || reduceMotion()) {
      slide.reset();
      return;
    }
    const barWidth = Math.max(24, width / 3);
    void slide.play({
      duration: 1100,
      easing: "easeInOut",
      iterations: "infinite",
      keyframes: [
        { translateX: -barWidth },
        { translateX: width },
      ],
    });
  });

  const toneClass = computed(() => (props.tone === "success" ? "bg-success" : "bg-primary"));
  const indicatorClass = computed(() =>
    indeterminate()
      ? `h-full w-1/3 rounded-full ${toneClass()}`
      : `h-full rounded-full ${toneClass()} transition duration-180 ease-out motion-reduce:transition-none`,
  );

  return (
    <BaseProgress
      value={indeterminate() ? undefined : props.value}
      indeterminate={indeterminate()}
      accessibilityLabel={props.accessibilityLabel}
      testID={props.testID}
      class={`w-full ${props.class ?? ""}`}
      trackClass="h-2 w-full overflow-hidden rounded-full bg-muted"
      indicatorClass={indicatorClass()}
      indicatorStyle={indeterminate() ? { transform: slide.transform } : undefined}
      onLayout={({ bounds }) => {
        if (bounds.size.width > 0 && bounds.size.width !== trackWidth()) {
          trackWidth.set(bounds.size.width);
        }
      }}
    />
  );
}
