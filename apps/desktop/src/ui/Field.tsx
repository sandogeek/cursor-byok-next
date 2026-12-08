import { signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Input } from "nsh/base";
import { Button, IconButton } from "./Button";
import { Icon } from "./Icon";
import { colorMotion } from "./motion";

export const fieldInputClass = (invalid?: boolean) =>
  `min-h-8 min-w-0 rounded-(--radius) border bg-background px-2.5 text-sm text-foreground ${colorMotion} ${invalid ? "border-destructive" : "border-input"} focus:border-ring focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50`;

export function Field(props: {
  label: string;
  value: string;
  placeholder?: string;
  testID?: string;
  masked?: boolean;
  disabled?: boolean;
  keyboardType?: "default" | "url";
  invalid?: boolean;
  onChange: (value: string) => void;
}) {
  return (
    <View class="gap-1.5">
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <Input
        value={props.value}
        placeholder={props.placeholder}
        testID={props.testID}
        masked={props.masked}
        disabled={props.disabled}
        keyboardType={props.keyboardType}
        autoCorrect={false}
        autoCapitalize="none"
        accessibilityLabel={props.label}
        onChange={({ value }) => props.onChange(value)}
        class={fieldInputClass(props.invalid)}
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
      <View class="flex-row items-center gap-2">
        <Input
          value={props.value}
          placeholder={props.placeholder}
          testID={props.testID}
          disabled={props.disabled}
          autoCorrect={false}
          autoCapitalize="none"
          accessibilityLabel={props.label}
          onChange={({ value }) => props.onChange(value)}
          class={`${fieldInputClass()} flex-1`}
        />
        <IconButton
          label={props.browseLabel ?? t("common.browse")}
          icon="folderOpen"
          size="md"
          testID={`${props.testID ?? "dir"}-browse`}
          disabled={props.disabled}
          onPress={props.onBrowse}
        />
      </View>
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
        class={`${fieldInputClass()} flex-1`}
      />
      <Button
        variant="ghost"
        size="sm"
        label={shown() ? t("common.hide") : t("common.show")}
        accessibilityLabel={shown() ? t("common.hide") : t("common.show")}
        testID={`${props.testID ?? "secret"}-reveal`}
        disabled={props.disabled}
        onPress={() => shown.update((value) => !value)}
      />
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
    <View class={`min-h-8 flex-row items-center gap-2 rounded-(--radius) border border-input bg-card px-2.5 ${colorMotion}`}>
      <Icon name="search" size="sm" tone="muted" />
      <Input
        value={props.value}
        placeholder={props.placeholder}
        testID={props.testID}
        autoCorrect={false}
        autoCapitalize="none"
        accessibilityLabel={props.accessibilityLabel}
        onChange={({ value }) => props.onChange(value)}
        class="min-w-0 flex-1 bg-transparent text-sm text-foreground focus-visible:ring-0"
      />
    </View>
  );
}
