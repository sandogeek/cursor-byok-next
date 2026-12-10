import { createMotion, LayoutAnimation, reduceMotion, type Motion } from "nsh";

/** Shared continuity curve: fast start, smooth settle (cubic-bezier(.32, .72, 0, 1)). */
export const continuityEase: [number, number, number, number] = [0.32, 0.72, 0, 1];

export const motion = {
  instant: "duration-120 ease-out",
  fast: "duration-180 ease-soft",
  exit: "duration-120 ease-in",
  base: 240,
  slow: 360,
  capsuleDuration: 280,
  pageTransitionDuration: 240,
  headerTitleDistance: 8,
  pageShiftDistance: 12,
  reducedFadeDuration: 150,
  pageDuration: 180,
  pageDistance: 6,
  drillDistance: 14,
  dialogDuration: 260,
  dialogExitDuration: 170,
  dialogExpandDuration: 320,
  dialogDistance: 8,
  slideDuration: 200,
  distance: 8,
  /** Overflow labels: points per second, so a long title stays readable. */
  marqueeSpeed: 36,
  /** Still frames at each end of a ping-pong overflow label, in milliseconds. */
  marqueeHold: 1000,
} as const;

export const controlMotion = `transition ${motion.fast} motion-reduce:transition-none motion-reduce:active:scale-100`;
export const colorMotion = `transition-colors ${motion.instant} motion-reduce:transition-none`;

export const popupMotion = "transition duration-240 ease-continuity motion-reduce:transition-none";
export const popupStartingClass = "opacity-0 scale-[0.94] -translate-y-1";
export const popupEndingClass = "opacity-0 scale-[0.94] -translate-y-1 duration-160 ease-in";

export const popoverMotion = "transition duration-240 ease-continuity motion-reduce:transition-none";
export const popoverStartingClass = "opacity-0 -translate-y-1 scale-[0.94]";
export const popoverEndingClass = "opacity-0 -translate-y-1 scale-[0.94] duration-160 ease-in";

export type PopupPlacement = "top" | "bottom" | "left" | "right";
export type PopupAlign = "start" | "center" | "end";

/** Maps a popover's placement and alignment to the corner nearest its trigger. */
export function popupOriginClass(placement: PopupPlacement, align: PopupAlign): string {
  if (placement === "top") {
    return align === "start" ? "origin-bottom-left" : align === "center" ? "origin-bottom" : "origin-bottom-right";
  }
  if (placement === "left") {
    return align === "start" ? "origin-top-right" : align === "center" ? "origin-right" : "origin-bottom-right";
  }
  if (placement === "right") {
    return align === "start" ? "origin-top-left" : align === "center" ? "origin-left" : "origin-bottom-left";
  }
  return align === "start" ? "origin-top-left" : align === "center" ? "origin-top" : "origin-top-right";
}

export function popupSlideClass(placement: PopupPlacement, ending = false): string {
  const offset =
    placement === "top"
      ? "translate-y-1"
      : placement === "left"
        ? "translate-x-1"
        : placement === "right"
          ? "-translate-x-1"
          : "-translate-y-1";
  return ending
    ? `opacity-0 scale-[0.94] ${offset} duration-160 ease-in`
    : `opacity-0 scale-[0.94] ${offset}`;
}

/** Plays a capped 25ms staggered reveal for menu/select items after the popup opens halfway. */
export function playPopupItemStagger(target: Motion, index: number) {
  if (reduceMotion() || index < 0 || index >= 8) {
    target.reset();
    return;
  }
  void target.play({
    delay: 85 + index * 25,
    duration: 140,
    easing: "easeOut",
    keyframes: [
      { opacity: 0, translateY: -3 },
      { opacity: 1, translateY: 0 },
    ],
  });
}

/** Plays a directional continuity reveal (X or Y) with delayed opacity rise; degrades to 150ms fade under reduced motion. */
export function playDirectionalReveal(
  target: Motion,
  options: {
    axis: "x" | "y";
    direction: number;
    distance: number;
    duration?: number;
  },
) {
  if (reduceMotion()) {
    void target.play({
      keyframes: {
        opacity: [
          { offset: 0, value: 0.35, easing: "easeOut" },
          { offset: 1, value: 1 },
        ],
      },
      duration: motion.reducedFadeDuration,
      ignoreReduceMotion: true,
    });
    return;
  }
  const offset = (options.direction || 1) * options.distance;
  const duration = options.duration ?? motion.pageTransitionDuration;
  void target.play({
    keyframes: {
      opacity: [
        { offset: 0, value: 0, easing: "easeOut" },
        { offset: 0.4, value: 0.3, easing: "easeOut" },
        { offset: 1, value: 1 },
      ],
      ...(options.axis === "x"
        ? {
            translateX: [
              { offset: 0, value: offset, easing: continuityEase },
              { offset: 1, value: 0 },
            ],
          }
        : {
            translateY: [
              { offset: 0, value: offset, easing: continuityEase },
              { offset: 1, value: 0 },
            ],
          }),
    },
    duration,
  });
}

/** Schedules a continuity layout reflow for user-initiated filter, group move, or expand actions. */
export function configureReflowLayout(duration = 240) {
  if (reduceMotion()) return;
  LayoutAnimation.configureNext({
    duration,
    create: { type: "easeOut", property: "opacity", duration: Math.round(duration * 0.75) },
    update: { type: "bezier", bezier: continuityEase, duration },
    delete: { type: "easeIn", property: "opacity", duration: Math.round(duration * 0.55) },
  });
}

/** Sibling page entrance: short vertical rise + fade, bypassed with reduced motion. */
export function createPageReveal() {
  return createMotion({
    enter: {
      keyframes: [
        { opacity: 0, translateY: motion.pageDistance },
        { opacity: 1, translateY: 0 },
      ],
      duration: motion.pageDuration,
      easing: "easeOut",
    },
  });
}

/** Hierarchical detail push: subtle horizontal slide + fade, bypassed with reduced motion. */
export function createDrillReveal() {
  return createMotion({
    enter: {
      keyframes: [
        { opacity: 0, translateX: motion.drillDistance },
        { opacity: 1, translateX: 0 },
      ],
      duration: motion.base,
      easing: "easeOut",
    },
  });
}

/** Async result or tab panel arrival: gentle fade + 4pt lift, bypassed with reduced motion. */
export function createSectionReveal() {
  return createMotion({
    enter: {
      keyframes: [
        { opacity: 0, translateY: 4 },
        { opacity: 1, translateY: 0 },
      ],
      duration: motion.pageDuration,
      easing: "easeOut",
    },
  });
}

/** Replays a gentle 4pt lift + fade on an existing motion target with optional stagger delay. */
export function playSectionReveal(target: Motion, delay = 0) {
  if (reduceMotion()) {
    target.reset();
    return;
  }
  void target.play({
    delay,
    duration: motion.pageDuration,
    easing: "easeOut",
    keyframes: [
      { opacity: 0, translateY: 4 },
      { opacity: 1, translateY: 0 },
    ],
  });
}

/** Capped 30ms staggered section entrance for settings and detail sheets; bypassed with reduced motion. */
export function playSectionStagger(target: Motion, index: number, baseDelay = 0) {
  if (reduceMotion() || index < 0 || index >= 8) {
    target.reset();
    return;
  }
  void target.play({
    delay: baseDelay + index * 30,
    duration: 160,
    easing: "easeOut",
    keyframes: [
      { opacity: 0, translateY: 6 },
      { opacity: 1, translateY: 0 },
    ],
  });
}
