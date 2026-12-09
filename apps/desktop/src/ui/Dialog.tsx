import { cleanup, computed, createMotion, effect, reduceMotion, Scroll, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Dialog as BaseDialog } from "nsh/base";
import { Button } from "./Button";
import { Icon, type IconName } from "./Icon";
import { motion } from "./motion";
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
  /** Pins the frame and scrolls its body, keeping the action row inside the
   * border when the form is taller than the window can show. */
  scroll?: boolean;
  subHeader?: () => JSX.Element;
  /** Pinned directly above the footer buttons, outside the scroll viewport. */
  footerBanner?: () => JSX.Element;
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
  const isOpen = computed(() => Boolean(props.open));
  effect(() => {
    if (!isOpen()) return;
    const end = beginHostOverlay();
    cleanup(end);
  });
  const enter = createMotion();
  let wasOpen = false;
  effect(() => {
    const open = isOpen();
    if (open && !wasOpen) {
      if (!reduceMotion()) {
        void enter.play({
          keyframes: [
            { scale: 0.97, translateY: motion.dialogDistance },
            { scale: 1, translateY: 0 },
          ],
          duration: motion.dialogDuration,
          easing: "easeOut",
        });
      } else {
        enter.reset();
      }
    } else if (!open) {
      enter.reset();
    }
    wasOpen = open;
  });
  const wide = props.size === "xl";
  // A sheet is the wide frame without the wrapped Scroll: its child is a
  // full detail surface that brings its own scroll viewport.
  const sheet = props.size === "sheet";
  const scrolled = wide || Boolean(props.scroll);
  // The changelog / form dialogs and the provider detail sheet both get a
  // wider frame than the old 680px, so long Markdown and detail rows breathe.
  const width = () =>
    wide ? "w-[760px]" : sheet ? "w-[860px]" : props.size === "lg" ? "w-[460px]" : "w-96";
  // A sheet's child keeps the page's own `px-4` gutter, so the title and the
  // buttons share that edge instead of adding a second 20px inset.
  const gutter = sheet ? "px-4" : wide ? "px-5" : "";
  // NSH caps the popup at the window but lays its children out at their
  // content height: a body that shrinks to fit cannot shrink, so a long form
  // pushes its action row past the bottom border. A `scroll` dialog keeps its
  // natural height — the action row right under the last field instead of a
  // reserved band — and caps only the body. 450pt plus the header and footer
  // stays inside the 640pt minimum window with a margin; a taller form scrolls
  // under the pinned header and footer. The `xl` and sheet frames are tall
  // enough to stay fixed and let their body fill the middle.
  const shell = () =>
    wide || sheet
      ? `${width()} h-[720px] max-h-[88%] overflow-hidden`
      : props.scroll
        ? `${width()}`
        : `${width()} max-h-[88%]`;
  // Chrome stays compact: 16pt above the title, 12pt under the action row, and
  // 12pt between the header, the body and the footer.
  // Escape / backdrop always report `onCancel`. `closeOn*` decides whether
  // the dialog also closes natively (`onOpenChange(false)`). Dirty forms
  // set those flags false so the attempt can ask before discarding.
  return (
    <BaseDialog
      open={isOpen()}
      role="alertdialog"
      animation="fade"
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      closeOnEscape={props.closeOnEscape ?? true}
      closeOnBackdropPress={props.closeOnBackdropPress ?? true}
      onCancel={props.onCancel}
      onOpenChange={({ open }) => { if (!open) props.onCancel(); }}
      backdropClass="bg-scrim"
      style={{ transform: enter.transform }}
      class={`m-auto flex-col ${shell()} max-w-[90%] ${sheet ? "gap-0 p-0" : wide ? "gap-3 pt-4 pb-3" : "gap-3 px-5 pt-4 pb-3"} rounded-(--radius-lg) border border-border bg-popover shadow-lg`}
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
      <If when={scrolled && !wide}>
        <Scroll class="max-h-[450px]">
          {props.children}
        </Scroll>
      </If>
      <If when={!scrolled && !sheet}>
        {props.children}
      </If>
      <If when={sheet}>
        {props.children}
      </If>
      <If when={!sheet}>
        <If when={Boolean(props.footerBanner)}>
          <View class={`shrink-0 ${gutter}`}>{props.footerBanner?.()}</View>
        </If>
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