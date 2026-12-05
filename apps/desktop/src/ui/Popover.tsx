import { type JSX } from "nsh";
import { Popover as BasePopover } from "nsh/base";
import { hostOverlayBindings } from "./overlay";

const popupMotion =
  "origin-top-right transition duration-240 ease-out motion-reduce:transition-none";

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
      popupClass={`min-w-72 max-w-sm rounded-(--radius-lg) border border-border bg-popover p-3 shadow-lg ${popupMotion}`}
      popupStartingClass="opacity-0 translate-y-1 scale-[0.97]"
      popupEndingClass="opacity-0 translate-y-1 scale-[0.97] duration-180"
    >
      {props.children}
    </BasePopover>
  );
}
