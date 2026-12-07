import { Text, View } from "nsh";
import { Tab as BaseTab, Tabs as BaseTabs } from "nsh/base";
import { colorMotion } from "./motion";

export interface TabItem {
  value: string;
  title: string;
  badge?: string;
  disabled?: boolean;
  testID?: string;
}

/**
 * A segmented tab bar built on `nsh/base`'s `Tabs` and `Tab` with a native
 * spring-sliding indicator, roving arrow-key focus, and `tablist`/`tab` roles.
 */
export function Tabs(props: {
  label: string;
  value: string;
  items: TabItem[];
  fullWidth?: boolean;
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  return (
    <BaseTabs
      orientation="horizontal"
      accessibilityLabel={props.label}
      class={`relative flex-row items-center rounded-(--radius-inset) border border-border bg-segment-track p-0.5 ${props.fullWidth ? "w-full" : "w-fit"}`}
      indicatorClass="inset-y-0.5 rounded-(--radius) border border-segment-selected-border bg-segment-selected shadow-sm"
    >
      <Each of={props.items} key={(item) => item.value}>
        {(item) => {
          const selected = () => props.value === item().value;
          const isDisabled = () => Boolean(props.disabled || item().disabled);
          return (
            <BaseTab
              selected={selected()}
              disabled={isDisabled()}
              testID={item().testID}
              accessibilityLabel={item().title}
              onPress={() => props.onChange(item().value)}
              class={`group relative min-h-8 ${props.fullWidth ? "min-w-0 flex-1" : "shrink-0"} flex-row items-center justify-center gap-1.5 rounded-(--radius) px-3 ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45 ${selected() || isDisabled() ? "" : "hover:bg-segment-hover/70 active:bg-segment-selected/50"}`}
            >
              <Text
                class={`min-w-0 truncate text-xs ${colorMotion} ${selected() ? "font-medium text-segment-selected-foreground" : "text-muted-foreground group-hover:text-foreground"}`}
              >
                {item().title}
              </Text>
              <If when={item().badge}>
                <View
                  class={`rounded-full px-1.5 ${selected() ? "bg-muted" : "bg-muted/70"}`}
                >
                  <Text
                    class={`text-xs tabular-nums ${selected() ? "text-foreground" : "text-muted-foreground"}`}
                  >
                    {item().badge}
                  </Text>
                </View>
              </If>
            </BaseTab>
          );
        }}
      </Each>
    </BaseTabs>
  );
}
