import { type JSX } from "nsh";
import { Popover as BasePopover } from "nsh/base";
import { popoverEndingClass, popoverMotion, popoverStartingClass } from "./motion";
import { hostOverlayBindings } from "./overlay";

/**
 * Content anchored to a trigger. Escape and a press outside close it.
 */
export function Popover(props: {
  trigger: JSX.Element;
  children?: JSX.Element;
  open?: boolean;
  placement?: "top" | "bottom" | "left" | "right";
  align?: "start" | "center" | "end";
  offset?: number;
  onOpenChange?: (open: boolean) => void;
}) {
  const overlay = hostOverlayBindings();
  return (
    <BasePopover
      open={props.open}
      placement={props.placement ?? "bottom"}
      align={props.align ?? "end"}
      offset={props.offset ?? 6}
      onOpen={overlay.onOpen}
      onClose={overlay.onClose}
      onOpenChange={({ open }) => props.onOpenChange?.(open)}
      trigger={props.trigger}
      popupClass={`min-w-72 max-w-sm rounded-(--radius-lg) border border-border bg-popover p-3 shadow-lg ${popoverMotion}`}
      popupStartingClass={popoverStartingClass}
      popupEndingClass={popoverEndingClass}
    >
      {props.children}
    </BasePopover>
  );
}
