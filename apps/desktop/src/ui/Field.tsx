import { Text, token, View } from "nsh";
import { Input } from "nsh/base";
import { Icon } from "./Icon";
import { colorMotion } from "./motion";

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
        class={`min-h-8 rounded-(--radius) border bg-background px-2.5 text-sm text-foreground ${colorMotion} ${props.invalid ? "border-destructive" : "border-input"} focus:border-ring focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50`}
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
      <Icon name="search" size={14} color={token("muted-foreground")} />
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
