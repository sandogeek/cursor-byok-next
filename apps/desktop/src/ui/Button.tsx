import { Text, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Button as BaseButton } from "nsh/base";
import { Icon, type IconName } from "./Icon";
import { Tooltip } from "./Tooltip";
import { colorMotion, controlMotion } from "./motion";

export interface ButtonProps {
  children?: JSX.Element;
  label?: string;
  variant?: "primary" | "secondary" | "ghost";
  size?: "sm" | "md";
  disabled?: boolean;
  loading?: boolean;
  accessibilityLabel?: string;
  tooltip?: JSX.Element;
  testID?: string;
  onPress?: () => void;
}

export function Button(props: ButtonProps) {
  const variant = () => props.variant ?? "secondary";
  return (
    <BaseButton
      disabled={props.disabled || props.loading}
      accessibilityLabel={props.accessibilityLabel}
      tooltip={props.tooltip}
      testID={props.testID}
      onPress={props.onPress}
      class={`min-h-8 min-w-0 shrink flex-row items-center justify-center rounded-(--radius) text-sm ${props.size === "sm" ? "gap-1.5 px-3" : "gap-2 px-3.5"} ${controlMotion} active:scale-[0.97] focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 disabled:active:scale-100 ${variant() === "primary" ? "bg-primary text-primary-foreground hover:bg-primary-hover active:bg-primary-active" : variant() === "ghost" ? "bg-transparent text-muted-foreground hover:bg-muted hover:text-foreground active:bg-accent" : "border border-border/90 bg-card text-foreground hover:bg-muted/80 active:bg-accent"}`}
    >
      {props.children ?? <Text class={`min-w-0 truncate font-medium ${props.size === "sm" ? "text-xs" : "text-sm"}`}>{props.loading ? t("common.loading") : props.label}</Text>}
    </BaseButton>
  );
}

export function IconButton(props: {
  label: string;
  icon: IconName;
  size?: "sm" | "md";
  variant?: "ghost" | "outline";
  disabled?: boolean;
  loading?: boolean;
  testID?: string;
  onPress?: () => void;
}) {
  // Size is the hit target, variant is the look: an icon in a page header wants
  // the same 32pt frame as its neighbours without drawing its own border.
  const sizeClass = () => (props.size === "md" ? "size-8" : "size-6");
  const variantClass = () =>
    (props.variant ?? "ghost") === "outline"
      ? "border border-border/90 bg-card hover:bg-muted/80 active:bg-accent"
      : "bg-transparent hover:bg-muted active:bg-accent";
  const glyphSize = () => (props.size === "md" ? "md" : "sm");
  return (
    <BaseButton
      accessibilityLabel={props.label}
      testID={props.testID}
      tooltip={
        <Tooltip>
          <Text class="text-xs text-popover-foreground">{props.label}</Text>
        </Tooltip>
      }
      disabled={props.disabled || props.loading}
      onPress={props.onPress}
      class={`items-center justify-center rounded-(--radius) text-muted-foreground ${controlMotion} hover:text-foreground active:scale-95 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 disabled:active:scale-100 ${sizeClass()} ${variantClass()}`}
    >
      <Icon name={props.loading ? "ellipsis" : props.icon} size={glyphSize()} tone="muted" />
    </BaseButton>
  );
}
