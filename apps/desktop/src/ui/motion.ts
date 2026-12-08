import { createMotion } from "nsh";

export const motion = {
  instant: "duration-120 ease-out",
  fast: "duration-180 ease-soft",
  exit: "duration-120 ease-in",
  base: 240,
  slow: 360,
  pageDuration: 180,
  pageDistance: 6,
  drillDistance: 14,
  dialogDuration: 200,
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

export const popupMotion = `transition ${motion.fast} motion-reduce:transition-none`;
export const popupStartingClass = "opacity-0 scale-[0.97] -translate-y-1";
export const popupEndingClass = "opacity-0 scale-[0.97] -translate-y-1 duration-120 ease-in";

export const popoverMotion = "origin-top-right transition duration-240 ease-out motion-reduce:transition-none";
export const popoverStartingClass = "opacity-0 translate-y-1 scale-[0.97]";
export const popoverEndingClass = "opacity-0 translate-y-1 scale-[0.97] duration-180 ease-in";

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
