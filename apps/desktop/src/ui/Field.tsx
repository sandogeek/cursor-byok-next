import { signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Button as BaseButton, Input } from "nsh/base";
import { Button, IconButton } from "./Button";
import { Icon } from "./Icon";
import { colorMotion } from "./motion";

export const fieldInputClass = (invalid?: boolean, mono?: boolean) =>
  `min-h-8 min-w-0 rounded-(--radius) border bg-background/50 px-3 ${mono ? "font-mono text-xs" : "text-xs"} text-foreground ${colorMotion} ${invalid ? "border-destructive focus-visible:ring-destructive/25" : "border-border/90 hover:border-muted-foreground/45 focus:border-ring focus:bg-card focus:hover:border-ring disabled:hover:border-border/90 focus-visible:ring-ring/25"} focus-visible:ring-2 disabled:opacity-50`;

export function FieldInput(props: {
  value: string;
  placeholder?: string;
  testID?: string;
  masked?: boolean;
  disabled?: boolean;
  keyboardType?: "default" | "url";
  invalid?: boolean;
  mono?: boolean;
  accessibilityLabel: string;
  onChange: (value: string) => void;
}) {
  return (
    <Input
      value={props.value}
      placeholder={props.placeholder}
      testID={props.testID}
      masked={props.masked}
      disabled={props.disabled}
      keyboardType={props.keyboardType}
      autoCorrect={false}
      autoCapitalize="none"
      accessibilityLabel={props.accessibilityLabel}
      onChange={({ value }) => props.onChange(value)}
      class={fieldInputClass(props.invalid, props.mono)}
    />
  );
}

export function Field(props: {
  label: string;
  value: string;
  placeholder?: string;
  testID?: string;
  masked?: boolean;
  disabled?: boolean;
  keyboardType?: "default" | "url";
  invalid?: boolean;
  mono?: boolean;
  onChange: (value: string) => void;
}) {
  return (
    <View class="gap-1.5">
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <FieldInput
        value={props.value}
        placeholder={props.placeholder}
        testID={props.testID}
        masked={props.masked}
        disabled={props.disabled}
        keyboardType={props.keyboardType}
        invalid={props.invalid}
        mono={props.mono}
        accessibilityLabel={props.label}
        onChange={props.onChange}
      />
    </View>
  );
}

/** An inline path field with a trailing folder-picker control. */
export function DirInput(props: {
  value: string;
  displayValue?: string;
  placeholder?: string;
  clickToEdit?: boolean;
  testID?: string;
  disabled?: boolean;
  browseLabel?: string;
  accessibilityLabel: string;
  onBrowse: () => void;
  onChange: (value: string) => void;
}) {
  const editing = signal(false);
  const isEditing = () => !props.clickToEdit || editing();
  const shownText = () => props.value || props.displayValue || props.placeholder || "";
  const hasRealPath = () => Boolean(props.value || props.displayValue);
  return (
    <View class="flex-row items-center gap-2">
      <If when={!isEditing()}>
        <BaseButton
          testID={props.testID}
          accessibilityLabel={props.accessibilityLabel}
          disabled={props.disabled}
          onPress={() => editing.set(true)}
          class={`min-h-8 min-w-0 flex-1 flex-row items-center justify-between gap-2 rounded-(--radius) border border-dashed border-border bg-muted/25 px-2.5 text-left ${colorMotion} hover:border-input hover:bg-muted/50 active:bg-accent focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50`}
        >
          <Text
            class={`min-w-0 flex-1 truncate font-mono text-xs ${
              hasRealPath() ? "text-foreground" : "text-muted-foreground"
            }`}
          >
            {shownText()}
          </Text>
          <Icon name="pencil" size="xs" tone="muted" />
        </BaseButton>
      </If>
      <If when={isEditing()}>
        <Input
          autoFocus={Boolean(props.clickToEdit)}
          value={props.value}
          placeholder={props.displayValue || props.placeholder}
          testID={props.testID}
          disabled={props.disabled}
          autoCorrect={false}
          autoCapitalize="none"
          accessibilityLabel={props.accessibilityLabel}
          onChange={({ value }) => props.onChange(value)}
          onBlur={() => {
            if (props.clickToEdit) editing.set(false);
          }}
          onSubmit={() => {
            if (props.clickToEdit) editing.set(false);
          }}
          class={`${fieldInputClass(false, true)} flex-1`}
        />
      </If>
      <IconButton
        label={props.browseLabel ?? t("common.browse")}
        icon="folderOpen"
        size="md"
        variant="outline"
        testID={`${props.testID ?? "dir"}-browse`}
        disabled={props.disabled}
        onPress={props.onBrowse}
      />
    </View>
  );
}

/** A path field with a trailing folder-picker control. */
export function DirField(props: {
  label: string;
  value: string;
  placeholder?: string;
  testID?: string;
  disabled?: boolean;
  browseLabel?: string;
  onBrowse: () => void;
  onChange: (value: string) => void;
}) {
  return (
    <View class="gap-1.5">
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <DirInput
        value={props.value}
        placeholder={props.placeholder}
        testID={props.testID}
        disabled={props.disabled}
        browseLabel={props.browseLabel}
        accessibilityLabel={props.label}
        onBrowse={props.onBrowse}
        onChange={props.onChange}
      />
    </View>
  );
}

/** A secret field with Magpie's Show / Hide control on the trailing edge. */
export function SecretInput(props: {
  value: string;
  placeholder?: string;
  testID?: string;
  disabled?: boolean;
  accessibilityLabel: string;
  onChange: (value: string) => void;
}) {
  const shown = signal(false);
  return (
    <View class="flex-row items-center gap-2">
      <Input
        value={props.value}
        placeholder={props.placeholder}
        testID={props.testID}
        masked={!shown()}
        disabled={props.disabled}
        autoCorrect={false}
        autoCapitalize="none"
        accessibilityLabel={props.accessibilityLabel}
        onChange={({ value }) => props.onChange(value)}
        class={`${fieldInputClass(false, true)} flex-1`}
      />
      <Button
        variant="secondary"
        size="sm"
        accessibilityLabel={shown() ? t("common.hide") : t("common.show")}
        testID={`${props.testID ?? "secret"}-reveal`}
        disabled={props.disabled}
        onPress={() => shown.update((value) => !value)}
      >
        <Icon name={shown() ? "eyeOff" : "eye"} size="xs" tone="muted" />
        <Text class="text-xs">{shown() ? t("common.hide") : t("common.show")}</Text>
      </Button>
    </View>
  );
}

export function SearchField(props: {
  value: string;
  placeholder: string;
  accessibilityLabel: string;
  testID?: string;
  onChange: (value: string) => void;
}) {
  return (
    <View class={`min-h-8 flex-row items-center gap-2 rounded-(--radius) border border-border/80 bg-card/80 px-2.5 ${colorMotion} hover:border-muted-foreground/45 focus-within:border-ring focus-within:bg-card`}>
      <Icon name="search" size="sm" tone="muted" />
      <Input
        value={props.value}
        placeholder={props.placeholder}
        testID={props.testID}
        autoCorrect={false}
        autoCapitalize="none"
        accessibilityLabel={props.accessibilityLabel}
        onChange={({ value }) => props.onChange(value)}
        class="min-w-0 flex-1 bg-transparent text-xs text-foreground focus-visible:ring-0"
      />
    </View>
  );
}
