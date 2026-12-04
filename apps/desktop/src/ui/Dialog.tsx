import { cleanup, effect, Scroll, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Dialog as BaseDialog } from "nsh/base";
import { Button } from "./Button";
import { Icon, type IconName } from "./Icon";
import { beginHostOverlay } from "./overlay";

/**
 * A centered decision dialog. Without `confirmLabel` it only offers one
 * dismiss action, for panels whose content carries its own primary action
 * (a plugin's connection form).
 */
export function Dialog(props: {
  open: boolean;
  title: string;
  titleIcon?: IconName;
  description?: string;
  size?: "md" | "lg" | "xl";
  children?: JSX.Element;
  cancelLabel?: string;
  confirmLabel?: string;
  confirmTestID?: string;
  confirmDisabled?: boolean;
  confirmLoading?: boolean;
  onCancel: () => void;
  onConfirm?: () => void;
}) {
  effect(() => {
    if (!props.open) return;
    const end = beginHostOverlay();
    cleanup(end);
  });
  const width = () =>
    props.size === "xl" ? "w-[680px]" : props.size === "lg" ? "w-[460px]" : "w-96";
  return (
    <BaseDialog
      open={props.open}
      role="alertdialog"
      animation="fade"
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      onOpenChange={({ open }) => { if (!open) props.onCancel(); }}
      backdropClass="bg-scrim"
      class={`m-auto ${width()} max-h-screen max-w-[90%] gap-4 rounded-(--radius-lg) border border-border bg-popover p-5 shadow-lg`}
    >
      <View class="flex-row items-center gap-2">
        <If when={props.titleIcon}>
          <Icon name={props.titleIcon ?? "layers"} size="lg" />
        </If>
        <View class="min-w-0 flex-1 gap-2">
          <Text role="header" class="text-lg font-semibold text-popover-foreground">{props.title}</Text>
          <If when={props.description}>
            <Text class="text-sm text-muted-foreground">{props.description}</Text>
          </If>
        </View>
      </View>
      <If when={props.size === "xl"}>
        <Scroll class="min-h-0 flex-1" contentClass="gap-2.5 pr-1">
          {props.children}
        </Scroll>
      </If>
      <If when={props.size !== "xl"}>
        {props.children}
      </If>
      <View class="flex-row justify-end gap-2">
        <Button label={props.cancelLabel ?? t("common.cancel")} onPress={props.onCancel} />
        <If when={props.confirmLabel}>
          <Button
            label={props.confirmLabel ?? ""}
            variant="primary"
            testID={props.confirmTestID}
            disabled={props.confirmDisabled}
            loading={props.confirmLoading}
            onPress={props.onConfirm}
          />
        </If>
      </View>
    </BaseDialog>
  );
}