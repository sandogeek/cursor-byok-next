import { Scroll, type JSX } from "nsh";
import { Scrollbar } from "nsh/base";

/**
 * Registers the slim, edge-hugging scrollbar theme across all `<Scroll>` and
 * `<List>` viewports. Pairs with content-side padding (`PageScroll` and
 * per-card `contentClass` / `contentStyle`) so thumbs travel in the gutter
 * rather than over controls or trailing text.
 */
export function installScrollbarTheme(): void {
  const thumbMotion = "transition-colors duration-120 ease-out motion-reduce:transition-none";
  Scrollbar.setTheme({
    mode: "hover",
    motion: {
      idle: 1400,
      enter: 120,
      exit: 240,
      entrance: "fade",
      thumbHoverEntrance: "fade",
    },
    minThumbLength: 40,
    vertical: {
      class: "absolute inset-y-0 right-0 w-2.5 px-0.5 py-1",
      thumbClass: `w-full rounded-full bg-scrollbar-thumb ${thumbMotion} group-hover:bg-scrollbar-thumb-hover active:bg-scrollbar-thumb-hover`,
    },
    horizontal: {
      class: "absolute inset-x-0 bottom-0 h-2.5 px-1 py-0.5",
      thumbClass: `h-full rounded-full bg-scrollbar-thumb ${thumbMotion} group-hover:bg-scrollbar-thumb-hover active:bg-scrollbar-thumb-hover`,
    },
  });
}

/**
 * Full-height page scroll container whose trailing padding lives on the scroll
 * content instead of the outer shell, keeping the scrollbar in the 16px edge
 * gutter.
 */
export function PageScroll(props: {
  contentClass?: string;
  bottomClass?: string;
  children?: JSX.Element;
}) {
  const contentClass = () =>
    ["px-4", props.bottomClass ?? "pb-4", props.contentClass]
      .filter((part): part is string => Boolean(part && part.trim().length > 0))
      .join(" ");

  return (
    <Scroll class="min-h-0 flex-1" contentClass={contentClass()}>
      {props.children}
    </Scroll>
  );
}
