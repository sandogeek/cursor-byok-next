import {
  Animated,
  cleanup,
  createAnimatedValue,
  effect,
  reduceMotion,
  signal,
  Text,
  View,
  type CompositeAnimation,
} from "nsh";
import { Radio, RadioGroup } from "nsh/base";
import { colorMotion, continuityEase, motion } from "./motion";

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
  options: { value: string; title: string; testID?: string; disabled?: boolean }[];
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  const frames = new Map<string, Frame>();
  const indicator = signal<Frame | null>(null);
  const tx = createAnimatedValue(0);
  const ty = createAnimatedValue(0);
  const scaleX = createAnimatedValue(1);
  const scaleY = createAnimatedValue(1);
  const opacity = createAnimatedValue(0);
  let visible = false;
  let activeAnim: CompositeAnimation | null = null;

  const stopAnim = () => {
    activeAnim?.stop();
    activeAnim = null;
  };

  cleanup(stopAnim);

  const snapTo = (frame: Frame, nextOpacity: number) => {
    stopAnim();
    tx.set(frame.x);
    ty.set(frame.y);
    scaleX.set(1);
    scaleY.set(1);
    opacity.set(nextOpacity);
  };

  const syncIndicator = (animate: boolean) => {
    const next = frames.get(props.value);
    const prev = indicator();

    if (!next) {
      if (visible) {
        visible = false;
        stopAnim();
        if (animate) {
          activeAnim = Animated.timing(opacity, {
            toValue: 0,
            duration: motion.reducedFadeDuration,
            easing: "easeOut",
          });
          activeAnim.start();
        } else {
          opacity.set(0);
        }
      }
      return;
    }

    const sameFrame =
      prev !== null &&
      prev.x === next.x &&
      prev.y === next.y &&
      prev.width === next.width &&
      prev.height === next.height;

    if (sameFrame && visible) return;

    indicator.set(next);

    if (!animate || !prev || !visible) {
      visible = true;
      if (animate && !prev) {
        snapTo(next, 1);
      } else if (animate) {
        // Re-appearing from an unselected state (e.g. custom -> preset): snap position, fade in.
        snapTo(next, 0);
        activeAnim = Animated.timing(opacity, {
          toValue: 1,
          duration: motion.reducedFadeDuration,
          easing: "easeOut",
        });
        activeAnim.start();
      } else {
        snapTo(next, 1);
      }
      return;
    }

    if (reduceMotion()) {
      snapTo(next, 0.55);
      activeAnim = Animated.timing(opacity, {
        toValue: 1,
        duration: motion.reducedFadeDuration,
        easing: "easeOut",
      });
      activeAnim.start();
      return;
    }

    stopAnim();
    opacity.set(1);
    const initialScaleX = next.width > 0 ? prev.width / next.width : 1;
    const sameRow = Math.abs(next.y - prev.y) < 4;
    const horizontalMove = Math.abs(next.x - prev.x) > 2;
    const stretchX =
      sameRow && horizontalMove
        ? Math.min(Math.max(initialScaleX, 1) * 1.1, 1.22)
        : Math.max(initialScaleX, 1);
    const compressY = sameRow && horizontalMove ? 0.85 : 0.9;

    activeAnim = Animated.parallel([
      Animated.timing(tx, {
        toValue: next.x,
        duration: motion.capsuleDuration,
        easing: continuityEase,
      }),
      Animated.timing(ty, {
        toValue: next.y,
        duration: motion.capsuleDuration,
        easing: continuityEase,
      }),
      Animated.keyframes(scaleX, {
        duration: motion.capsuleDuration,
        keyframes: [
          { offset: 0, value: initialScaleX, easing: continuityEase },
          { offset: 0.42, value: stretchX, easing: "easeOut" },
          { offset: 1, value: 1 },
        ],
      }),
      Animated.keyframes(scaleY, {
        duration: motion.capsuleDuration,
        keyframes: [
          { offset: 0, value: 1, easing: "easeOut" },
          { offset: 0.42, value: compressY, easing: "easeInOut" },
          { offset: 1, value: 1 },
        ],
      }),
    ]);
    activeAnim.start();
  };

  effect(() => {
    void props.value;
    syncIndicator(true);
  });

  return (
    <RadioGroup
      accessibilityLabel={props.label}
      class="w-fit max-w-full rounded-(--radius-lg) border border-border/50 bg-segment-track p-1"
    >
      <View class="relative flex-row flex-wrap gap-0.5">
        <If when={indicator()}>
          {(frame) => (
            <View
              class="absolute left-0 top-0 rounded-(--radius) border border-segment-selected-border/50 bg-segment-selected shadow-sm"
              style={{
                pointerEvents: "none",
                width: frame().width,
                height: frame().height,
                opacity,
                transformOrigin: "left center",
                transform: [
                  { translateX: tx },
                  { translateY: ty },
                  { scaleX },
                  { scaleY },
                ],
              }}
            />
          )}
        </If>
        <Each of={props.options} key={(option) => option.value}>
          {(option) => {
            const selected = () => props.value === option().value;
            const itemDisabled = () => Boolean(props.disabled || option().disabled);
            return (
              <Radio
                checked={selected()}
                disabled={itemDisabled()}
                testID={option().testID}
                accessibilityLabel={option().title}
                onChange={() => {
                  if (!itemDisabled()) props.onChange(option().value);
                }}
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
                class={`group min-h-6 shrink-0 flex-row items-center justify-center rounded-(--radius) border px-3 ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring ${
                  selected()
                    ? indicator()
                      ? "border-transparent"
                      : "border-segment-selected-border/50 bg-segment-selected shadow-sm"
                    : itemDisabled()
                      ? "border-transparent"
                      : "border-transparent hover:bg-segment-hover/70 active:bg-segment-selected/60"
                } disabled:opacity-45`}
              >
                <Text class={`text-xs ${colorMotion} ${selected() ? "font-medium text-segment-selected-foreground" : "text-muted-foreground group-hover:text-foreground"}`}>{option().title}</Text>
              </Radio>
            );
          }}
        </Each>
      </View>
    </RadioGroup>
  );
}