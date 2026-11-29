import { t } from "nsh/i18n";
import type { LocalizedText, PluginInfo } from "cursor-byok-next/native";
import { localized } from "../ui/localized";
import type { JsonValue, ViewNode } from "../ui/pluginViewProtocol";

function resourceStatus(status: string): string {
  return status === "ready"
    ? t("plugins.gateway.ready")
    : status === "cooling"
      ? t("plugins.gateway.cooling")
      : status === "invalid"
        ? t("plugins.gateway.invalid")
        : status;
}

function refreshButton(
  plugin: PluginInfo,
  provider: PluginInfo["providers"][number],
  storageError: string | null | undefined,
  busy: boolean,
  activeAction?: string | null,
): ViewNode {
  const refreshEvent = `refresh:${provider.id}`;
  return {
    type: "Button",
    key: refreshEvent,
    props: {
      label: t("plugins.action.refreshCatalog"),
      size: "sm",
      loading: activeAction !== undefined ? activeAction === refreshEvent : busy,
      disabled: busy || !provider.configured || Boolean(storageError),
    },
    events: {
      onPress: refreshEvent,
    },
  };
}

export function formFieldStorageKey(
  pluginId: string,
  resourceType: string,
  fieldId: string,
): string {
  return `${pluginId}:${resourceType}:${fieldId}`;
}

/**
 * The "add account" form: every resource type's add methods, each with its
 * fields and the actions that follow a save (save, refresh the live catalog).
 */
export function buildManifestFormTree(
  plugin: PluginInfo,
  formValues: Record<string, string>,
  busy: boolean,
  activeAction?: string | null,
): ViewNode | null {
  const resources = plugin.resources ?? [];
  const providers = plugin.providers ?? [];
  const storageError = resources.find((item) => item.storageError)?.storageError;
  const sections: ViewNode[] = [];

  for (const resourceType of resources) {
    if (resourceType.add.length === 0) continue;
    for (const method of resourceType.add) {
      const fieldNodes: ViewNode[] = method.fields.map((field) => {
        const key = formFieldStorageKey(plugin.id, resourceType.resourceType, field.id);
        return {
          type: "Field",
          key: `field:${field.id}`,
          props: { label: localized(field.label) },
          children: [
            {
              type: "Input",
              key: `input:${field.id}`,
              props: {
                value: formValues[key] ?? "",
                placeholder: localized(field.placeholder),
                secret: field.fieldType === "secret",
                keyboardType: field.fieldType === "url" ? "url" : "default",
                name: field.id,
              },
              events: {
                onChange: `change:${key}`,
              },
            },
          ],
        };
      });

      const submitEvent = `submit:${resourceType.resourceType}:${method.id}`;
      const actionButtons: ViewNode[] = [
        {
          type: "Button",
          key: submitEvent,
          props: {
            label: t("plugins.action.save"),
            variant: "primary",
            loading: activeAction !== undefined ? activeAction === submitEvent : busy,
            disabled: busy || !plugin.runtimeReady || Boolean(storageError),
          },
          events: {
            onPress: submitEvent,
          },
        },
        ...providers
          .filter(
            (item) => item.resourceType === resourceType.resourceType && item.catalog === "live",
          )
          .map((item) => refreshButton(plugin, item, storageError, busy, activeAction)),
      ];

      sections.push({
        type: "Stack",
        key: `form:${resourceType.resourceType}:${method.id}`,
        props: { direction: "column", gap: "md" },
        children: [
          {
            type: "Text",
            key: "title",
            props: { variant: "title", role: "header" },
            children: [localized(method.displayName) || localized(resourceType.displayName)],
          },
          ...fieldNodes,
          {
            type: "Stack",
            key: `actions:${resourceType.resourceType}:${method.id}`,
            props: { direction: "row", gap: "sm" },
            children: actionButtons,
          },
        ],
      });
    }
  }

  if (sections.length === 0) return null;
  return {
    type: "Stack",
    key: `manifest-forms:${plugin.id}`,
    props: { direction: "column", gap: "lg" },
    children: sections,
  };
}

/**
 * The "manage accounts" body: saved resources per type, then each provider's
 * catalog with its refresh action.
 */
export function buildManifestCatalogTree(
  plugin: PluginInfo,
  busy: boolean,
  activeAction?: string | null,
): ViewNode | null {
  const resources = plugin.resources ?? [];
  const providers = plugin.providers ?? [];
  const storageError = resources.find((item) => item.storageError)?.storageError;
  const sections: ViewNode[] = [];

  for (const resourceType of resources) {
    const children: ViewNode[] = [
      {
        type: "Stack",
        key: "header",
        props: { direction: "row", align: "center", justify: "between", gap: "sm" },
        children: [
          {
            type: "Text",
            key: "title",
            props: { variant: "title", role: "header" },
            children: [localized(resourceType.displayName) || t("plugins.gateways.title")],
          },
          {
            type: "Text",
            key: "count",
            props: { variant: "caption", tone: "muted" },
            children: [
              t("plugins.card.resourceCount", { count: resourceType.resources.length }),
            ],
          },
        ],
      },
    ];

    if (resourceType.storageError) {
      children.push(
        {
          type: "Text",
          key: "storage-error",
          props: { role: "alert", tone: "warning" },
          children: [resourceType.storageError],
        },
        {
          type: "Button",
          key: `retry:${resourceType.resourceType}`,
          props: {
            label: t("plugins.resources.retry"),
            size: "sm",
            loading:
              activeAction !== undefined
                ? activeAction === `retry:${resourceType.resourceType}`
                : busy,
            disabled: busy,
          },
          events: {
            onPress: `retry:${resourceType.resourceType}`,
          },
        },
      );
    } else {
      children.push({
        type: "List",
        key: "items",
        props: {
          emptyText:
            resourceType.resourceType === "gateway"
              ? t("plugins.gateways.empty")
              : t("plugins.resources.empty"),
        },
        children: resourceType.resources.map(
          (item): ViewNode => ({
            type: "ListItem",
            key: item.id,
            props: {
              title: item.displayName,
              subtitle: item.message || resourceStatus(item.status),
            },
            children: [
              {
                type: "Button",
                key: `remove:${item.id}`,
                props: {
                  label: t("common.remove"),
                  size: "sm",
                  disabled: busy,
                },
                events: {
                  onPress: `remove:${resourceType.resourceType}:${item.id}`,
                },
              },
            ],
          }),
        ),
      });
    }

    sections.push({
      type: "Stack",
      key: `resources:${resourceType.resourceType}`,
      props: { direction: "column", gap: "md" },
      children,
    });
  }

  for (const provider of providers) {
    if (provider.models.length === 0 && provider.catalog !== "live") continue;
    const countText = t("plugins.models.count", {
      count: provider.models.length,
      note:
        provider.catalogError && provider.models.length > 0
          ? t("plugins.models.stale")
          : t("plugins.models.local"),
    });

    const header: ViewNode[] = [
      {
        type: "Text",
        key: "title",
        props: { variant: "title", role: "header" },
        children: [t("plugins.models.title")],
      },
      {
        type: "Stack",
        key: "actions",
        props: { direction: "row", align: "center", gap: "sm" },
        children: [
          {
            type: "Text",
            key: "count",
            props: { variant: "caption", tone: "muted" },
            children: [countText],
          },
          ...(provider.catalog === "live"
            ? [refreshButton(plugin, provider, storageError, busy, activeAction)]
            : []),
        ],
      },
    ];

    const cardChildren: ViewNode[] = [
      {
        type: "Stack",
        key: "header",
        props: { direction: "row", align: "center", justify: "between", gap: "sm" },
        children: header,
      },
    ];

    if (provider.catalogError) {
      cardChildren.push({
        type: "Text",
        key: "catalog-error",
        props: { role: "alert", tone: "warning" },
        children: [provider.catalogError],
      });
    }

    if (provider.models.length === 0 && !storageError && !provider.catalogError) {
      cardChildren.push({
        type: "Text",
        key: "empty",
        props: { tone: "muted" },
        children: [t("plugins.models.empty")],
      });
    } else if (provider.models.length > 0) {
      cardChildren.push({
        type: "List",
        key: "models",
        children: provider.models.map(
          (model): ViewNode => ({
            type: "ListItem",
            key: model.id,
            props: {
              title: model.displayName,
              subtitle: model.id,
            },
          }),
        ),
      });
    }

    sections.push({
      type: "Stack",
      key: `models:${provider.id}`,
      props: { direction: "column", gap: "md" },
      children: cardChildren,
    });
  }

  if (sections.length === 0) return null;
  return {
    type: "Stack",
    key: `manifest-catalog:${plugin.id}`,
    props: { direction: "column", gap: "lg" },
    children: sections,
  };
}

export type ManifestMethodLookup = (
  resourceType: string,
  methodId: string,
) => Array<{ id: string; required: boolean; label: LocalizedText }> | undefined;

/**
 * Parses the action token carried in `ViewNode.events` for host-built manifest trees.
 *
 * Unlike SDK trees (whose values are reconciler handler IDs), manifest trees are rendered
 * and dispatched entirely inside the host, so the token is self-describing.
 */
export function parseManifestEvent(
  actionToken: string,
  data: Record<string, JsonValue> | undefined,
):
  | { kind: "change"; fieldKey: string; value: string }
  | { kind: "submit"; resourceType: string; methodId: string }
  | { kind: "refresh"; providerId: string }
  | { kind: "remove"; resourceType: string; resourceId: string }
  | { kind: "retry" }
  | null {
  if (actionToken === "retry" || actionToken.startsWith("retry:")) return { kind: "retry" };
  if (actionToken.startsWith("change:")) {
    const fieldKey = actionToken.slice("change:".length);
    const value = typeof data?.value === "string" ? data.value : "";
    return { kind: "change", fieldKey, value };
  }
  if (actionToken.startsWith("submit:")) {
    const rest = actionToken.slice("submit:".length);
    const sep = rest.indexOf(":");
    if (sep > 0) {
      return {
        kind: "submit",
        resourceType: rest.slice(0, sep),
        methodId: rest.slice(sep + 1),
      };
    }
  }
  if (actionToken.startsWith("refresh:")) {
    return { kind: "refresh", providerId: actionToken.slice("refresh:".length) };
  }
  if (actionToken.startsWith("remove:")) {
    const rest = actionToken.slice("remove:".length);
    const sep = rest.indexOf(":");
    if (sep > 0) {
      return {
        kind: "remove",
        resourceType: rest.slice(0, sep),
        resourceId: rest.slice(sep + 1),
      };
    }
  }
  return null;
}