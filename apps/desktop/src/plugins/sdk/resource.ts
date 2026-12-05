import type { JsonValue, LocalizedText, PluginContext } from "./plugin.ts";

/**
 * 资源是插件定义的私有记录(通常是上游账号),由 Provider 消费。
 * 宿主负责持久化、列表和每次调用的资源选择;插件只负责创建、投影和解释资源。
 */
export type ResourceState =
  | { status: "ready" }
  | { status: "cooling"; retryAtMs?: number; message?: string }
  | { status: "invalid"; message?: string };

/** 由添加流程或导入产生的新资源。 */
export type ResourceDraft = {
  /** 去重键:宿主按 (资源类型, key) 执行 upsert。 */
  key: string;
  /** 凭证与插件私有字段;永远不会展示给用户。 */
  privateData: JsonValue;
  /** 缺省为 ready。 */
  state?: ResourceState;
};

/** 宿主已持久化的一条资源。 */
export type ResourceSnapshot = {
  /** 宿主分配的标识,区别于插件的去重键。 */
  id: string;
  type: string;
  key: string;
  privateData: JsonValue;
  state: ResourceState;
};

/** 宿主原子应用到单条资源上的部分更新。 */
export type ResourcePatch = {
  privateData?: JsonValue;
  state?: ResourceState;
};

export type ResourceMetric = {
  id: string;
  label: LocalizedText;
  unit: "percent" | "count";
  /** percent 指标表示剩余占比,0..100。 */
  value: number;
  resetAtMs?: number;
};

/** 单条资源的用户可见投影;不得泄露凭证。displayName 是数据(如邮箱),保持纯字符串。 */
export type ResourceView = {
  displayName: string;
  description?: LocalizedText;
  metrics?: ResourceMetric[];
};

/**
 * 表单添加流程。宿主绘制字段并提交;插件只校验并返回 draft,不在未持久化前访问网络。
 * 连通性由随后的 live `models.list` 报告。
 */
export type FormAddMethod = {
  type: "form";
  id: string;
  displayName: LocalizedText;
  fields: FormAddField[];
  submit(values: Record<string, string>, context: PluginContext): Promise<ResourceDraft[]>;
};

export type FormAddField = {
  id: string;
  label: LocalizedText;
  type: "url" | "secret" | "text";
  required?: boolean;
  placeholder?: LocalizedText;
};

export type ResourceAddMethod = FormAddMethod;

export type ResourceSupport = {
  type: string;
  displayName: LocalizedText;
  add?: ResourceAddMethod[];
  present(resource: ResourceSnapshot): ResourceView;
  /** 用户主动触发时重新读取上游状态(额度、凭证有效性)。 */
  refresh?(resource: ResourceSnapshot, context: PluginContext): Promise<ResourcePatch>;
  /** 可选的上游撤销;宿主随后删除本地记录。 */
  remove?(resource: ResourceSnapshot, context: PluginContext): Promise<void>;
};
