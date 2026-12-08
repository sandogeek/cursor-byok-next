import { type JSX } from "nsh";
import {
  ContextMenu as BaseContextMenu,
  Menu as BaseMenu,
  MenuItem as BaseMenuItem,
  MenuSeparator as BaseMenuSeparator,
} from "nsh/base";
import { colorMotion, popupEndingClass, popupMotion, popupStartingClass } from "./motion";
import { hostOverlayBindings } from "./overlay";

const menuPopupClass = `min-w-44 rounded-(--radius) border border-border bg-popover p-1 shadow-lg ${popupMotion}`;
const menuItemClass = `rounded-(--radius) px-3 py-1.5 text-sm text-popover-foreground ${colorMotion} hover:bg-muted active:bg-muted disabled:opacity-45`;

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
      popupStartingClass={popupStartingClass}
      popupEndingClass={popupEndingClass}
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
  tooltip?: string;
  onSelect?: () => void;
}) {
  return (
    <BaseMenuItem disabled={props.disabled} tooltip={props.tooltip} onSelect={props.onSelect} class={menuItemClass}>
      {props.children}
    </BaseMenuItem>
  );
}

/** A line between groups of items in a `Menu` or `ContextMenu`. */
export function MenuSeparator() {
  return <BaseMenuSeparator class="mx-1 my-1 border-t border-border" />;
}

/**
 * Commands about the view under the pointer: the secondary button opens it
 * where the pointer is on the desktops; a held finger opens it on touch screens.
 */
export function ContextMenu(props: {
  trigger: JSX.Element;
  disabled?: boolean;
  children?: JSX.Element;
}) {
  const overlay = hostOverlayBindings();
  return (
    <BaseContextMenu
      offset={2}
      disabled={props.disabled}
      popupClass={menuPopupClass}
      popupStartingClass={popupStartingClass}
      popupEndingClass={popupEndingClass}
      backdropClass="bg-black/40"
      onOpen={overlay.onOpen}
      onClose={overlay.onClose}
      trigger={props.trigger}
    >
      {props.children}
    </BaseContextMenu>
  );
}
