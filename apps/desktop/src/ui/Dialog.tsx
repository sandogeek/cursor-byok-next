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
  size?: "md" | "lg" | "xl" | "sheet";
  subHeader?: () => JSX.Element;
  children?: JSX.Element;
  cancelLabel?: string;
  cancelTestID?: string;
  confirmLabel?: string;
  confirmTestID?: string;
  confirmDisabled?: boolean;
  confirmLoading?: boolean;
  closeOnEscape?: boolean;
  closeOnBackdropPress?: boolean;
  onCancel: () => void;
  onConfirm?: () => void;
}) {
  effect(() => {
    if (!props.open) return;
    const end = beginHostOverlay();
    cleanup(end);
  });
  const wide = props.size === "xl";
  // A sheet is the wide frame without the wrapped Scroll: its child is a
  // full detail surface that brings its own scroll viewport.
  const sheet = props.size === "sheet";
  const framed = wide || sheet;
  // The changelog / form dialogs and the provider detail sheet both get a
  // wider frame than the old 680px, so long Markdown and detail rows breathe.
  const width = () =>
    wide ? "w-[760px]" : sheet ? "w-[860px]" : props.size === "lg" ? "w-[460px]" : "w-96";
  // A sheet's child keeps the page's own `px-4` gutter, so the title and the
  // buttons share that edge instead of adding a second 20px inset.
  const gutter = sheet ? "px-4" : wide ? "px-5" : "";
  // NSH Scroll has no content intrinsic size. `flex-1 min-h-0` inside a
  // shrink-to-fit dialog therefore collapses to 0 — the add-provider form
  // showed only its title and buttons. Magpie's framed editor gives the
  // sheet a bounded height and lets the field list fill the middle.
  // 720 leaves 40pt above and below in the 1200×800 default window, while
  // `max-h-screen` still keeps the frame inside a window the user shrank.
  const shell = () =>
    framed
      ? `${width()} h-[720px] max-h-screen overflow-hidden`
      : `${width()} max-h-screen`;
  // Escape / backdrop always report `onCancel`. `closeOn*` decides whether
  // the dialog also closes natively (`onOpenChange(false)`). Dirty forms
  // set those flags false so the attempt can ask before discarding.
  return (
    <BaseDialog
      open={props.open}
      role="alertdialog"
      animation="fade"
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      closeOnEscape={props.closeOnEscape ?? true}
      closeOnBackdropPress={props.closeOnBackdropPress ?? true}
      onCancel={props.onCancel}
      onOpenChange={({ open }) => { if (!open) props.onCancel(); }}
      backdropClass="bg-scrim"
      class={`m-auto flex-col ${shell()} max-w-[90%] ${sheet ? "gap-0 p-0" : wide ? "gap-4 py-5" : "gap-4 p-5"} rounded-(--radius-lg) border border-border bg-popover shadow-lg`}
    >
      <If when={!sheet}>
        <View class={`shrink-0 flex-row items-center gap-2 ${gutter}`}>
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
        <If when={Boolean(props.subHeader)}>
          <View class={`shrink-0 ${gutter}`}>{props.subHeader?.()}</View>
        </If>
      </If>
      <If when={wide}>
        <Scroll class="min-h-0 flex-1" contentClass="gap-2.5 px-5">
          {props.children}
        </Scroll>
      </If>
      <If when={!wide}>
        {props.children}
      </If>
      <If when={!sheet}>
        <View class={`shrink-0 flex-row justify-end gap-2 ${gutter}`}>
          <Button
            label={props.cancelLabel ?? t("common.cancel")}
            testID={props.cancelTestID}
            onPress={props.onCancel}
          />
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
      </If>
    </BaseDialog>
  );
}