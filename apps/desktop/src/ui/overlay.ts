import { signal } from "nsh";

let overlayCount = 0;
const overlayOpen = signal(false);

/** True while any host Dialog, Menu, or Popover is open. */
export function hostOverlayOpen(): boolean {
  return overlayOpen();
}

/** Increments the host overlay count until the returned function runs. */
export function beginHostOverlay(): () => void {
  overlayCount += 1;
  if (overlayCount === 1) overlayOpen.set(true);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    overlayCount = Math.max(0, overlayCount - 1);
    if (overlayCount === 0) overlayOpen.set(false);
  };
}

/** `onOpen` / `onClose` pair for Menu, Select, and other host popups. */
export function hostOverlayBindings(): { onOpen: () => void; onClose: () => void } {
  let end: (() => void) | undefined;
  return {
    onOpen: () => {
      end?.();
      end = beginHostOverlay();
    },
    onClose: () => {
      end?.();
      end = undefined;
    },
  };
}
