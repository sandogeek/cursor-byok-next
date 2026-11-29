import { effect, signal, Text, View } from "nsh";
import { Button as BaseButton, Input as BaseInput, Progress as BaseProgress } from "nsh/base";
import { t } from "nsh/i18n";
import { Button } from "./Button";
import { colorMotion, controlMotion } from "./motion";
import {
  encodePathSegment,
  NODE_TYPE_SET,
  sanitizeEvents,
  sanitizeProps,
  type HandlerId,
  type JsonPrimitive,
  type JsonValue,
  type ViewNode,
} from "./pluginViewProtocol";
import { SelectField } from "./Select";
import { StatusBadge } from "./Surface";
import { Switch } from "./Switch";

/**
 * Host -> plugin event dispatch.
 *
 * `handlerId` is the opaque token stored in `ViewNode.events[eventName]`; it is what the
 * SDK registered for the closure. It is not the event name (`onPress` etc.) — the event
 * name only selects the slot on the node.
 */
export type PluginViewEventHandler = (
  nodeId: string,
  handlerId: string,
  data?: Record<string, JsonValue>,
) => void;

interface FormFieldEntry {
  owner: symbol;
  value: JsonPrimitive;
}

interface FormContext {
  set: (owner: symbol, name: string, value: JsonPrimitive) => void;
  delete: (owner: symbol, name: string) => void;
  submit: () => void;
}

function registerFormField(
  form: FormContext | undefined,
  getName: () => string | undefined,
  getValue: () => JsonPrimitive,
): (value: JsonPrimitive) => void {
  const owner = Symbol();
  effect(() => {
    const name = getName();
    const value = getValue();
    if (!form || !name) return;
    form.set(owner, name, value);
    return () => form.delete(owner, name);
  });
  return (value) => {
    const name = getName();
    if (form && name) form.set(owner, name, value);
  };
}

function asString(value: JsonValue | undefined): string | undefined {
  return typeof value === "string" ? value : undefined;
}

function asBoolean(value: JsonValue | undefined): boolean | undefined {
  return typeof value === "boolean" ? value : undefined;
}

function asNumber(value: JsonValue | undefined): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

export function childSlotKey(child: ViewNode | string, index: number): string {
  if (typeof child === "string") return `text:${index}`;
  if (child.key !== undefined) return `node:${child.type}:key:${encodePathSegment(child.key)}`;
  return `node:${child.type}:index:${index}`;
}

function stackClass(props: Record<string, JsonValue>): string {
  const dir = props.direction === "row" ? "flex-row" : "flex-col";
  const wrap = props.wrap === true ? "flex-wrap" : "";
  const gapMap: Record<string, string> = {
    none: "gap-0",
    xs: "gap-1",
    sm: "gap-2",
    md: "gap-3",
    lg: "gap-4",
  };
  const alignMap: Record<string, string> = {
    start: "items-start",
    center: "items-center",
    end: "items-end",
    stretch: "items-stretch",
  };
  const justifyMap: Record<string, string> = {
    start: "justify-start",
    center: "justify-center",
    end: "justify-end",
    between: "justify-between",
  };
  const padMap: Record<string, string> = {
    none: "p-0",
    sm: "p-2",
    md: "p-3",
    lg: "p-4",
  };
  const surfaceMap: Record<string, string> = {
    none: "",
    card: "rounded-(--radius-lg) border border-border bg-card",
    inset: "rounded-(--radius) border border-border bg-muted/40",
  };

  return [
    dir,
    wrap,
    gapMap[asString(props.gap) ?? "md"] ?? "gap-3",
    alignMap[asString(props.align) ?? ""] ?? "",
    justifyMap[asString(props.justify) ?? ""] ?? "",
    padMap[asString(props.padding) ?? "none"] ?? "p-0",
    surfaceMap[asString(props.surface) ?? "none"] ?? "",
  ]
    .filter(Boolean)
    .join(" ");
}

function textClass(props: Record<string, JsonValue>): string {
  const variantMap: Record<string, string> = {
    body: "text-sm",
    caption: "text-xs",
    title: "text-sm font-semibold",
    mono: "font-mono text-xs",
  };
  const toneMap: Record<string, string> = {
    default: "text-foreground",
    muted: "text-muted-foreground",
    success: "text-success",
    warning: "text-warning",
    destructive: "text-destructive",
  };
  const selectable = props.selectable === true ? "select-text" : "";
  return [
    variantMap[asString(props.variant) ?? "body"] ?? "text-sm",
    toneMap[asString(props.tone) ?? "default"] ?? "text-foreground",
    selectable,
  ]
    .filter(Boolean)
    .join(" ");
}

/**
 * Collects direct text (`string`) children. By protocol constraint, `Text` nodes only
 * carry string children (component children are rejected at the Rust & SDK boundaries).
 */
function collectText(children: Array<ViewNode | string> | undefined): string {
  if (!children) return "";
  let out = "";
  for (const child of children) {
    if (typeof child === "string") out += child;
  }
  return out;
}

function PluginStackNode(props: {
  node: () => ViewNode;
  path: () => string;
  props: () => Record<string, JsonValue>;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  return (
    <View class={stackClass(props.props())}>
      <NodeChildren
        children={() => props.node().children ?? []}
        parentPath={props.path}
        form={props.form}
        loadingTimeoutMs={props.loadingTimeoutMs}
        onEvent={props.onEvent}
      />
    </View>
  );
}

function PluginTextNode(props: { node: () => ViewNode; props: () => Record<string, JsonValue> }) {
  const role = () => {
    const raw = asString(props.props().role);
    return raw === "header" || raw === "alert" ? raw : undefined;
  };
  return (
    <Text role={role()} class={textClass(props.props())}>
      {collectText(props.node().children)}
    </Text>
  );
}

function PluginButtonNode(props: {
  node: () => ViewNode;
  path: () => string;
  props: () => Record<string, JsonValue>;
  events: () => Record<string, HandlerId>;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  const loadingTimedOut = signal(false);

  effect(() => {
    const busy = asBoolean(props.props().loading) === true;
    const timeout = props.loadingTimeoutMs === undefined ? 5000 : props.loadingTimeoutMs;
    if (!busy || timeout === null || timeout <= 0) {
      loadingTimedOut.set(false);
      return;
    }
    const timer = setTimeout(() => {
      loadingTimedOut.set(true);
    }, timeout);
    return () => {
      clearTimeout(timer);
      loadingTimedOut.set(false);
    };
  });

  const variant = () => {
    const raw = asString(props.props().variant);
    return raw === "primary" || raw === "ghost" ? raw : "secondary";
  };
  const size = () => (asString(props.props().size) === "sm" ? "sm" : "md");
  const effectiveLoading = () => asBoolean(props.props().loading) === true && !loadingTimedOut();
  const label = () => asString(props.props().label) ?? collectText(props.node().children);

  return (
    <View class="gap-1">
      <Button
        label={label()}
        variant={variant()}
        size={size()}
        loading={effectiveLoading()}
        disabled={asBoolean(props.props().disabled) === true || effectiveLoading()}
        testID={asString(props.props().testID)}
        onPress={() => {
          const handlerId = props.events().onPress;
          if (handlerId) props.onEvent(props.path(), handlerId, {});
          if (asBoolean(props.props().submit) === true) {
            props.form?.submit();
          }
        }}
      />
      <If when={loadingTimedOut()}>
        <Text class="text-xs text-warning">{t("plugins.view.actionTimeout")}</Text>
      </If>
    </View>
  );
}

function PluginInputNode(props: {
  path: () => string;
  props: () => Record<string, JsonValue>;
  events: () => Record<string, HandlerId>;
  form?: FormContext;
  onEvent: PluginViewEventHandler;
}) {
  const initial = asString(props.props().value) ?? "";
  const localValue = signal(initial);
  let lastPropValue = initial;
  const pendingEchoes: string[] = [];

  effect(() => {
    const incoming = asString(props.props().value) ?? "";
    if (incoming === lastPropValue) return;
    lastPropValue = incoming;
    const echoIdx = pendingEchoes.indexOf(incoming);
    if (echoIdx >= 0) {
      pendingEchoes.splice(0, echoIdx + 1);
      return;
    }
    if (incoming !== localValue()) {
      pendingEchoes.length = 0;
      localValue.set(incoming);
    }
  });

  const syncFormValue = registerFormField(
    props.form,
    () => asString(props.props().name),
    localValue,
  );

  const keyboardType = () => (asString(props.props().keyboardType) === "url" ? "url" : "default");

  return (
    <BaseInput
      value={localValue()}
      placeholder={asString(props.props().placeholder)}
      masked={asBoolean(props.props().secret) === true}
      disabled={asBoolean(props.props().disabled) === true}
      keyboardType={keyboardType()}
      testID={asString(props.props().testID)}
      autoCorrect={false}
      autoCapitalize="none"
      onChange={({ value }) => {
        pendingEchoes.push(value);
        if (pendingEchoes.length > 32) pendingEchoes.shift();
        localValue.set(value);
        syncFormValue(value);
        const handlerId = props.events().onChange;
        if (handlerId) props.onEvent(props.path(), handlerId, { value });
      }}
      onSubmit={() => {
        const handlerId = props.events().onSubmit;
        if (handlerId) props.onEvent(props.path(), handlerId, { value: localValue() });
        props.form?.submit();
      }}
      class={`min-h-8 rounded-(--radius) border border-input bg-background px-2.5 text-sm text-foreground ${colorMotion} focus:border-ring focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45`}
    />
  );
}

function PluginSelectNode(props: {
  path: () => string;
  props: () => Record<string, JsonValue>;
  events: () => Record<string, HandlerId>;
  form?: FormContext;
  onEvent: PluginViewEventHandler;
}) {
  const items = () => {
    const raw = props.props().options;
    if (!Array.isArray(raw)) return [];
    const out: Array<{ value: string; title: string }> = [];
    for (const item of raw) {
      if (item && typeof item === "object" && !Array.isArray(item)) {
        const value = (item as Record<string, JsonValue>).value;
        const label = (item as Record<string, JsonValue>).label;
        if (typeof value === "string" && typeof label === "string") {
          out.push({ value, title: label });
        }
      }
    }
    return out;
  };
  const selected = () => asString(props.props().value) ?? "";
  const syncFormValue = registerFormField(
    props.form,
    () => asString(props.props().name),
    selected,
  );

  return (
    <SelectField
      label={asString(props.props().label)}
      accessibilityLabel={asString(props.props().label) ?? "Select"}
      testID={asString(props.props().testID)}
      value={selected()}
      items={items()}
      disabled={asBoolean(props.props().disabled) === true}
      onChange={(value) => {
        syncFormValue(value);
        const handlerId = props.events().onChange;
        if (handlerId) props.onEvent(props.path(), handlerId, { value });
      }}
    />
  );
}

function PluginSwitchNode(props: {
  path: () => string;
  props: () => Record<string, JsonValue>;
  events: () => Record<string, HandlerId>;
  form?: FormContext;
  onEvent: PluginViewEventHandler;
}) {
  const checked = () => asBoolean(props.props().value) === true;
  const syncFormValue = registerFormField(
    props.form,
    () => asString(props.props().name),
    checked,
  );
  const label = () => asString(props.props().label) ?? "";

  return (
    <View class="flex-row items-center gap-2">
      <Switch
        checked={checked()}
        label={label() || "Switch"}
        testID={asString(props.props().testID)}
        disabled={asBoolean(props.props().disabled) === true}
        onChange={({ checked: next }) => {
          syncFormValue(next);
          const handlerId = props.events().onChange;
          if (handlerId) props.onEvent(props.path(), handlerId, { value: next });
        }}
      />
      <If when={Boolean(label())}>
        <Text class="text-sm text-foreground">{label()}</Text>
      </If>
    </View>
  );
}

function PluginListNode(props: {
  node: () => ViewNode;
  path: () => string;
  props: () => Record<string, JsonValue>;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  const children = () => props.node().children ?? [];
  const emptyText = () => asString(props.props().emptyText);

  return (
    <View class="gap-2">
      <If when={children().length === 0 && Boolean(emptyText())}>
        <Text class="text-sm text-muted-foreground">{emptyText() ?? ""}</Text>
      </If>
      <If when={children().length > 0}>
        <NodeChildren
          children={children}
          parentPath={props.path}
          form={props.form}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      </If>
    </View>
  );
}

function PluginListItemNode(props: {
  node: () => ViewNode;
  path: () => string;
  props: () => Record<string, JsonValue>;
  events: () => Record<string, HandlerId>;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  const title = () => asString(props.props().title) ?? "";
  const subtitle = () => asString(props.props().subtitle) ?? "";
  const accessory = () => asString(props.props().accessory) ?? "";
  const pressHandlerId = () => props.events().onPress;

  const content = (
    <View class="min-w-0 flex-1 flex-row items-center justify-between gap-3">
      <View class="min-w-0 flex-1 gap-0.5">
        <Text class="text-sm text-foreground">{title()}</Text>
        <If when={Boolean(subtitle())}>
          <Text class="text-xs text-muted-foreground">{subtitle()}</Text>
        </If>
      </View>
      <If when={Boolean(accessory())}>
        <Text class="shrink-0 font-mono text-xs text-muted-foreground">{accessory()}</Text>
      </If>
      <If when={(props.node().children?.length ?? 0) > 0}>
        <View class="shrink-0 flex-row items-center gap-2">
          <NodeChildren
            children={() => props.node().children ?? []}
            parentPath={props.path}
            form={props.form}
            loadingTimeoutMs={props.loadingTimeoutMs}
            onEvent={props.onEvent}
          />
        </View>
      </If>
    </View>
  );

  return (
    <If
      when={Boolean(pressHandlerId())}
      else={
        <View class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border px-3 py-2">
          {content}
        </View>
      }
    >
      <BaseButton
        disabled={asBoolean(props.props().disabled) === true}
        onPress={() => {
          const handlerId = pressHandlerId();
          if (handlerId) props.onEvent(props.path(), handlerId, {});
        }}
        class={`flex-row items-center justify-between gap-3 rounded-(--radius) border border-border bg-card px-3 py-2 ${controlMotion} hover:bg-muted active:bg-secondary focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45`}
      >
        {content}
      </BaseButton>
    </If>
  );
}

function PluginFormNode(props: {
  node: () => ViewNode;
  path: () => string;
  props: () => Record<string, JsonValue>;
  events: () => Record<string, HandlerId>;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  const formStore = new Map<string, FormFieldEntry>();
  const gapMap: Record<string, string> = {
    none: "gap-0",
    xs: "gap-1",
    sm: "gap-2",
    md: "gap-3",
    lg: "gap-4",
  };
  const setField = (owner: symbol, name: string, value: JsonPrimitive) => {
    formStore.set(name, { owner, value });
  };
  const deleteField = (owner: symbol, name: string) => {
    if (formStore.get(name)?.owner === owner) {
      formStore.delete(name);
    }
  };
  const submitForm = () => {
    const handlerId = props.events().onSubmit;
    if (!handlerId) return;
    const values: Record<string, JsonValue> = {};
    for (const [key, entry] of formStore.entries()) {
      values[key] = entry.value;
    }
    props.onEvent(props.path(), handlerId, { values });
  };
  const formContext: FormContext = { set: setField, delete: deleteField, submit: submitForm };

  return (
    <View class={gapMap[asString(props.props().gap) ?? "md"] ?? "gap-3"}>
      <NodeChildren
        children={() => props.node().children ?? []}
        parentPath={props.path}
        form={formContext}
        loadingTimeoutMs={props.loadingTimeoutMs}
        onEvent={props.onEvent}
      />
    </View>
  );
}

function PluginFieldNode(props: {
  node: () => ViewNode;
  path: () => string;
  props: () => Record<string, JsonValue>;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  const label = () => asString(props.props().label) ?? "";
  const hint = () => asString(props.props().hint) ?? "";
  const error = () => asString(props.props().error) ?? "";

  return (
    <View class="gap-1.5">
      <If when={Boolean(label())}>
        <Text class="text-xs text-muted-foreground">{label()}</Text>
      </If>
      <NodeChildren
        children={() => props.node().children ?? []}
        parentPath={props.path}
        form={props.form}
        loadingTimeoutMs={props.loadingTimeoutMs}
        onEvent={props.onEvent}
      />
      <If when={Boolean(error())}>
        <Text role="alert" class="text-xs text-destructive">{error()}</Text>
      </If>
      <If when={!error() && Boolean(hint())}>
        <Text class="text-xs text-muted-foreground">{hint()}</Text>
      </If>
    </View>
  );
}

function PluginBadgeNode(props: { props: () => Record<string, JsonValue> }) {
  const label = () => asString(props.props().label) ?? "";
  const tone = () => {
    const raw = asString(props.props().tone);
    return raw === "success" || raw === "warning" ? raw : "neutral";
  };
  return <StatusBadge label={label()} tone={tone()} />;
}

function PluginProgressNode(props: { props: () => Record<string, JsonValue> }) {
  const value = () => asNumber(props.props().value);
  const label = () => asString(props.props().label) ?? "";

  return (
    <View class="gap-1.5">
      <If when={Boolean(label())}>
        <Text class="text-xs text-muted-foreground">{label()}</Text>
      </If>
      <BaseProgress
        value={value() === undefined ? undefined : value()! * 100}
        indeterminate={value() === undefined}
        accessibilityLabel={label() || "Progress"}
        trackClass="h-2 w-full overflow-hidden rounded-full bg-muted"
        indicatorClass="h-full rounded-full bg-primary"
      />
    </View>
  );
}

function PluginDividerNode(props: { props: () => Record<string, JsonValue> }) {
  const vertical = () => asString(props.props().orientation) === "vertical";
  return <View class={vertical() ? "w-px self-stretch bg-border" : "h-px w-full bg-border"} />;
}

function NodeChildren(props: {
  children: () => Array<ViewNode | string>;
  parentPath: () => string;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  return (
    <Each of={props.children()} key={(child, index) => childSlotKey(child, index)}>
      {(child, index) => (
        <If
          when={typeof child() === "string"}
          else={
            <PluginNodeView
              node={() => child() as ViewNode}
              path={() => {
                const current = child() as ViewNode;
                const seg =
                  current.key !== undefined ? encodePathSegment(current.key) : String(index());
                return `${props.parentPath()}/${seg}`;
              }}
              form={props.form}
              loadingTimeoutMs={props.loadingTimeoutMs}
              onEvent={props.onEvent}
            />
          }
        >
          <Text class="text-sm text-foreground">{String(child())}</Text>
        </If>
      )}
    </Each>
  );
}

function PluginNodeView(props: {
  node: () => ViewNode;
  path: () => string;
  form?: FormContext;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  const cleanProps = () => sanitizeProps(props.node().type, props.node().props);
  const cleanEvents = () => sanitizeEvents(props.node().events, props.node().type);
  const nodeType = props.node().type;

  if (!NODE_TYPE_SET.has(nodeType)) {
    return <View class="hidden" />;
  }

  switch (nodeType) {
    case "Stack":
      return (
        <PluginStackNode
          node={props.node}
          path={props.path}
          props={cleanProps}
          form={props.form}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      );
    case "Text":
      return <PluginTextNode node={props.node} props={cleanProps} />;
    case "Button":
      return (
        <PluginButtonNode
          node={props.node}
          path={props.path}
          props={cleanProps}
          events={cleanEvents}
          form={props.form}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      );
    case "Input":
      return (
        <PluginInputNode
          path={props.path}
          props={cleanProps}
          events={cleanEvents}
          form={props.form}
          onEvent={props.onEvent}
        />
      );
    case "Select":
      return (
        <PluginSelectNode
          path={props.path}
          props={cleanProps}
          events={cleanEvents}
          form={props.form}
          onEvent={props.onEvent}
        />
      );
    case "Switch":
      return (
        <PluginSwitchNode
          path={props.path}
          props={cleanProps}
          events={cleanEvents}
          form={props.form}
          onEvent={props.onEvent}
        />
      );
    case "List":
      return (
        <PluginListNode
          node={props.node}
          path={props.path}
          props={cleanProps}
          form={props.form}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      );
    case "ListItem":
      return (
        <PluginListItemNode
          node={props.node}
          path={props.path}
          props={cleanProps}
          events={cleanEvents}
          form={props.form}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      );
    case "Form":
      return (
        <PluginFormNode
          node={props.node}
          path={props.path}
          props={cleanProps}
          events={cleanEvents}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      );
    case "Field":
      return (
        <PluginFieldNode
          node={props.node}
          path={props.path}
          props={cleanProps}
          form={props.form}
          loadingTimeoutMs={props.loadingTimeoutMs}
          onEvent={props.onEvent}
        />
      );
    case "Badge":
      return <PluginBadgeNode props={cleanProps} />;
    case "Progress":
      return <PluginProgressNode props={cleanProps} />;
    case "Divider":
      return <PluginDividerNode props={cleanProps} />;
    default:
      return <View class="hidden" />;
  }
}

/** Renders a validated declarative `ViewNode` tree using host `src/ui/` controls. */
export function PluginViewTree(props: {
  tree: () => ViewNode | null;
  loadingTimeoutMs?: number | null;
  onEvent: PluginViewEventHandler;
}) {
  return (
    <If when={Boolean(props.tree())}>
      <PluginNodeView
        node={() => props.tree()!}
        path={() => "root"}
        loadingTimeoutMs={props.loadingTimeoutMs}
        onEvent={props.onEvent}
      />
    </If>
  );
}
