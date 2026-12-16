import { cleanup, computed, createMotion, effect, reduceMotion, Scroll, signal, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Dialog as BaseDialog } from "nsh/base";
import { Button } from "./Button";
import { headingWeightClass } from "./fonts";
import { Icon, type IconName } from "./Icon";
import { continuityEase, motion } from "./motion";
import { beginHostOverlay } from "./overlay";

/**
 * Relative transform from a dialog's resting frame back to its trigger card or
 * mini-bar, used to expand from and shrink back into the originating surface.
 */
export interface DialogOrigin {
  dx: number;
  dy: number;
  scaleX: number;
  scaleY: number;
}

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
  /** Optional trigger-surface geometry to expand from and shrink back to. */
  origin?: DialogOrigin | null;
  /** Pins the frame and scrolls its body, keeping the action row inside the
   * border when the form is taller than the window can show. */
  scroll?: boolean;
  subHeader?: () => JSX.Element;
  /** Pinned directly above the footer buttons, outside the scroll viewport. */
  footerBanner?: () => JSX.Element;
  children?: JSX.Element;
  cancelLabel?: string;
  cancelTestID?: string;
  cancelDisabled?: boolean;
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
  const renderedOpen = signal(Boolean(props.open));
  const closing = signal(false);

  effect(() => {
    if (!renderedOpen()) return;
    const end = beginHostOverlay();
    cleanup(end);
  });

  const frameMotion = createMotion();
  const bodyMotion = createMotion();
  let wasOpen = Boolean(props.open);
  let lastOrigin: DialogOrigin | null = null;
  let transitionToken = 0;

  effect(() => {
    const open = isOpen();
    if (open && !wasOpen) {
      transitionToken += 1;
      closing.set(false);
      renderedOpen.set(true);
      const origin = props.origin ?? null;
      lastOrigin = origin;
      if (reduceMotion()) {
        bodyMotion.reset();
        void frameMotion.play({
          keyframes: [
            { opacity: 0 },
            { opacity: 1 },
          ],
          duration: motion.reducedFadeDuration,
          easing: "easeOut",
          ignoreReduceMotion: true,
        });
      } else if (origin) {
        void frameMotion.play({
          keyframes: {
            opacity: [
              { offset: 0, value: 0.72, easing: "easeOut" },
              { offset: 0.35, value: 1 },
              { offset: 1, value: 1 },
            ],
            translateX: [
              { offset: 0, value: origin.dx, easing: continuityEase },
              { offset: 1, value: 0 },
            ],
            translateY: [
              { offset: 0, value: origin.dy, easing: continuityEase },
              { offset: 1, value: 0 },
            ],
            scaleX: [
              { offset: 0, value: origin.scaleX, easing: continuityEase },
              { offset: 1, value: 1 },
            ],
            scaleY: [
              { offset: 0, value: origin.scaleY, easing: continuityEase },
              { offset: 1, value: 1 },
            ],
          },
          duration: motion.dialogExpandDuration,
        });
        void bodyMotion.play({
          keyframes: {
            opacity: [
              { offset: 0, value: 0 },
              { offset: 0.45, value: 0, easing: "easeOut" },
              { offset: 1, value: 1 },
            ],
          },
          duration: motion.dialogExpandDuration,
        });
      } else {
        bodyMotion.reset();
        void frameMotion.play({
          keyframes: [
            { opacity: 0, scale: 0.96, translateY: motion.dialogDistance },
            { opacity: 1, scale: 1, translateY: 0 },
          ],
          duration: motion.dialogDuration,
          easing: continuityEase,
        });
      }
    } else if (!open && wasOpen) {
      const token = ++transitionToken;
      closing.set(true);
      const origin = props.origin ?? lastOrigin;
      const exitPromise = reduceMotion()
        ? frameMotion.play({
            keyframes: [
              { opacity: 1 },
              { opacity: 0 },
            ],
            duration: motion.reducedFadeDuration,
            easing: "easeOut",
            ignoreReduceMotion: true,
          })
        : origin
          ? frameMotion.play({
              keyframes: {
                opacity: [
                  { offset: 0, value: 1, easing: "easeIn" },
                  { offset: 0.75, value: 0.65, easing: "easeIn" },
                  { offset: 1, value: 0 },
                ],
                translateX: [
                  { offset: 0, value: 0, easing: continuityEase },
                  { offset: 1, value: origin.dx },
                ],
                translateY: [
                  { offset: 0, value: 0, easing: continuityEase },
                  { offset: 1, value: origin.dy },
                ],
                scaleX: [
                  { offset: 0, value: 1, easing: continuityEase },
                  { offset: 1, value: origin.scaleX },
                ],
                scaleY: [
                  { offset: 0, value: 1, easing: continuityEase },
                  { offset: 1, value: origin.scaleY },
                ],
              },
              duration: motion.dialogExitDuration,
            })
          : frameMotion.play({
              keyframes: [
                { opacity: 1, scale: 1, translateY: 0 },
                { opacity: 0, scale: 0.96, translateY: 6 },
              ],
              duration: motion.dialogExitDuration,
              easing: continuityEase,
            });
      void exitPromise.finally(() => {
        if (token === transitionToken && !isOpen()) {
          closing.set(false);
          renderedOpen.set(false);
          frameMotion.reset();
          bodyMotion.reset();
        }
      });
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
      open={renderedOpen()}
      role="alertdialog"
      animation="fade"
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      closeOnEscape={props.closeOnEscape ?? true}
      closeOnBackdropPress={props.closeOnBackdropPress ?? true}
      onCancel={props.onCancel}
      onOpenChange={({ open }) => {
        if (!open) {
          transitionToken += 1;
          closing.set(false);
          renderedOpen.set(false);
          frameMotion.reset();
          bodyMotion.reset();
          props.onCancel();
        }
      }}
      backdropClass={`transition-opacity duration-160 motion-reduce:transition-none ${closing() ? "bg-transparent" : "bg-scrim"}`}
      style={frameMotion.style}
      class={`m-auto flex-col ${shell()} max-w-[90%] ${sheet ? "gap-0 p-0" : wide ? "gap-3 pt-4 pb-3" : "gap-3 px-5 pt-4 pb-3"} rounded-(--radius-lg) border border-border bg-popover shadow-lg`}
    >
      <If when={!sheet}>
        <View class={`shrink-0 gap-2 ${gutter}`}>
          <View class="flex-row items-center gap-2">
            <If when={props.titleIcon}>
              <Icon name={props.titleIcon ?? "layers"} size="lg" />
            </If>
            <Text role="header" class={`min-w-0 flex-1 text-lg text-popover-foreground ${headingWeightClass()}`}>{props.title}</Text>
          </View>
          <If when={props.description}>
            <Text class="text-sm text-muted-foreground">{props.description}</Text>
          </If>
        </View>
        <If when={Boolean(props.subHeader)}>
          <View class={`shrink-0 ${gutter}`}>{props.subHeader?.()}</View>
        </If>
      </If>
      <If when={wide}>
        <Scroll class="min-h-0 flex-1" contentClass="gap-2.5 px-5">
          <View style={bodyMotion.style}>{props.children}</View>
        </Scroll>
      </If>
      <If when={scrolled && !wide}>
        <Scroll class="max-h-[450px]">
          <View style={bodyMotion.style}>{props.children}</View>
        </Scroll>
      </If>
      <If when={!scrolled && !sheet}>
        <View style={bodyMotion.style}>{props.children}</View>
      </If>
      <If when={sheet}>
        <View class="min-h-0 flex-1" style={bodyMotion.style}>
          {props.children}
        </View>
      </If>
      <If when={!sheet}>
        <If when={Boolean(props.footerBanner)}>
          <View class={`shrink-0 ${gutter}`}>{props.footerBanner?.()}</View>
        </If>
        <View class={`shrink-0 flex-row justify-end gap-2 ${gutter}`}>
          <Button
            label={props.cancelLabel ?? t("common.cancel")}
            testID={props.cancelTestID}
            disabled={props.cancelDisabled}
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