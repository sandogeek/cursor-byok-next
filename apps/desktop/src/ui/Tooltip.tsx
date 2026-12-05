import { Text, type JSX } from "nsh";
import { Button as BaseButton, Tooltip as BaseTooltip } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion } from "./motion";

const tooltipMotion =
  "transition duration-120 ease-out motion-reduce:transition-none";

/**
 * Styled floating tooltip bubble wrapping `nsh/base`'s `Tooltip`.
 */
export function Tooltip(props: {
  children?: JSX.Element;
  placement?: "top" | "bottom" | "left" | "right";
  align?: "start" | "center" | "end";
  delay?: number;
  class?: string;
}) {
  return (
    <BaseTooltip
      placement={props.placement ?? "top"}
      align={props.align ?? "center"}
      delay={props.delay ?? 250}
      class={`max-w-72 rounded-(--radius) border border-border bg-popover px-2.5 py-2 shadow-md ${tooltipMotion} ${props.class ?? ""}`}
      startingClass="opacity-0 scale-[0.97]"
      endingClass="opacity-0 scale-[0.97]"
    >
      {props.children}
    </BaseTooltip>
  );
}

/**
 * Compact info icon button that reveals a styled multi-line explanation on
 * pointer hover or keyboard focus.
 */
export function InfoTip(props: {
  accessibilityLabel: string;
  content: string;
}) {
  return (
    <BaseButton
      accessibilityLabel={props.accessibilityLabel}
      hitSlop={4}
      tooltip={
        <Tooltip>
          <Text class="text-xs leading-relaxed text-popover-foreground">
            {props.content}
          </Text>
        </Tooltip>
      }
      class={`size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground opacity-70 ${colorMotion} hover:bg-muted hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring`}
    >
      <Icon name="info" size="xs" tone="muted" />
    </BaseButton>
  );
}
