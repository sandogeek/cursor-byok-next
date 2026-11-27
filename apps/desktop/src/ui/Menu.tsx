import { type JSX } from "nsh";
import { Menu as BaseMenu, MenuItem as BaseMenuItem } from "nsh/base";
import { hostOverlayBindings } from "./overlay";

const menuPopupClass = "min-w-44 rounded-(--radius) border border-border bg-popover p-1 shadow-lg";
const menuItemClass = "rounded-(--radius) px-3 py-1.5 text-sm text-popover-foreground hover:bg-muted active:bg-muted disabled:opacity-45";

export function Menu(props: {
  trigger: JSX.Element;
  children?: JSX.Element;
  offset?: number;
}) {
  const overlay = hostOverlayBindings();
  return (
    <BaseMenu
      offset={props.offset ?? 4}
      popupClass={menuPopupClass}
      backdropClass="bg-black/40"
      onOpen={overlay.onOpen}
      onClose={overlay.onClose}
      trigger={props.trigger}
    >
      {props.children}
    </BaseMenu>
  );
}

export function MenuItem(props: {
  children?: JSX.Element;
  disabled?: boolean;
  onSelect?: () => void;
}) {
  return (
    <BaseMenuItem disabled={props.disabled} onSelect={props.onSelect} class={menuItemClass}>
      {props.children}
    </BaseMenuItem>
  );
}
