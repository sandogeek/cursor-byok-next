import { Input } from "nsh/base";
import { Text, View, effect, signal } from "nsh";
import { t } from "nsh/i18n";
import type {
  ModelHeaderView,
  ModelPriceTierView,
  ModelPriceView,
  ProtocolKind,
  ProviderModelView,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { Chip } from "../ui/Chip";
import { Dialog } from "../ui/Dialog";
import { fieldInputClass } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { SelectField } from "../ui/Select";
import { Switch } from "../ui/Switch";

const INHERIT_PROTOCOL = "inherit";
const EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

type PriceTierDraft = {
  above: string;
  input: string;
  output: string;
  cacheRead: string;
  cacheWrite: string;
};

const parseTokens = (raw: string): number | null | "invalid" => {
  const value = raw.trim().toLowerCase();
  if (!value) return null;
  const match = /^(\d+)(k|m)?$/.exec(value);
  if (!match) return "invalid";
  const count = Number(match[1]);
  const scale = match[2] === "k" ? 1_000 : match[2] === "m" ? 1_000_000 : 1;
  const tokens = count * scale;
  return Number.isSafeInteger(tokens) && tokens > 0 ? tokens : "invalid";
};

const formatTokens = (value: number | null | undefined) =>
  value === null || value === undefined ? "" : String(value);

const parsePrice = (raw: string): number | "invalid" => {
  const value = raw.trim().replace(",", ".");
  if (!value) return 0;
  const price = Number(value);
  return Number.isFinite(price) && price >= 0 ? price : "invalid";
};

const formatPrice = (value: number | null | undefined) =>
  value === null || value === undefined ? "" : String(value);

function PriceBox(props: {
  label: string;
  value: string;
  invalid?: boolean;
  testID?: string;
  onChange: (value: string) => void;
}) {
  return (
    <View class="gap-1">
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <Input
        value={props.value}
        placeholder="0"
        testID={props.testID}
        keyboardType="numbers-and-punctuation"
        autoCorrect={false}
        autoCapitalize="none"
        accessibilityLabel={props.label}
        onChange={({ value }) => props.onChange(value)}
        class={`${fieldInputClass(props.invalid)} w-24 font-mono tabular-nums`}
      />
    </View>
  );
}

/**
 * One model's full configuration, edited as a draft: nothing is written until
 * the provider detail page saves, as Magpie's model sheet stages `modelPrefs`.
 */
export function ModelSettingsDialog(props: {
  open: boolean;
  model: () => ProviderModelView | null;
  busy: () => boolean;
  onCancel: () => void;
  onRestore: () => void;
  onSave: (next: ProviderModelView) => void;
}) {
  const id = signal("");
  const displayName = signal("");
  const protocol = signal<string>(INHERIT_PROTOCOL);
  const images = signal(false);
  const fast = signal(true);
  const truncateCallId = signal(false);
  const maxOutput = signal("");
  const contextWindow = signal("");
  const systemPrompt = signal("");
  const priceInput = signal("");
  const priceOutput = signal("");
  const priceCacheRead = signal("");
  const priceCacheWrite = signal("");
  const priceCacheWrite1h = signal("");
  const tiers = signal<PriceTierDraft[]>([]);
  const efforts = signal<string[]>([...EFFORTS]);
  const headers = signal<ModelHeaderView[]>([]);

  let lastStamp = "";
  effect(() => {
    const open = props.open;
    const model = props.model();
    if (!open || !model) {
      lastStamp = "";
      return;
    }
    const stamp = `${model.id}|${JSON.stringify(model)}`;
    if (stamp === lastStamp) return;
    lastStamp = stamp;
    id.set(model.id);
    displayName.set(model.displayName ?? "");
    protocol.set(model.protocol ?? INHERIT_PROTOCOL);
    images.set(model.images);
    fast.set(model.fast);
    truncateCallId.set(model.callIdPolicy === "truncate-64");
    maxOutput.set(formatTokens(model.maxOutputTokens));
    contextWindow.set(formatTokens(model.contextWindow));
    systemPrompt.set(model.systemPrompt ?? "");
    priceInput.set(formatPrice(model.price?.input));
    priceOutput.set(formatPrice(model.price?.output));
    priceCacheRead.set(formatPrice(model.price?.cacheRead));
    priceCacheWrite.set(formatPrice(model.price?.cacheWrite));
    priceCacheWrite1h.set(formatPrice(model.price?.cacheWrite1h));
    tiers.set(
      (model.price?.tiers ?? []).map((tier: ModelPriceTierView) => ({
        above: formatTokens(tier.above),
        input: formatPrice(tier.input),
        output: formatPrice(tier.output),
        cacheRead: formatPrice(tier.cacheRead),
        cacheWrite: formatPrice(tier.cacheWrite),
      })),
    );
    efforts.set(model.efforts && model.efforts.length > 0 ? [...model.efforts] : [...EFFORTS]);
    headers.set(model.headers.map((header: ModelHeaderView) => ({ ...header })));
  });

  const toggleEffort = (effort: string) => {
    efforts.update((prev) =>
      prev.includes(effort) ? prev.filter((item) => item !== effort) : [...prev, effort],
    );
  };

  const updateTier = (index: number, patch: Partial<PriceTierDraft>) => {
    tiers.update((prev) =>
      prev.map((tier, at) => (at === index ? { ...tier, ...patch } : tier)),
    );
  };

  const addTier = () => {
    tiers.update((prev) => [
      ...prev,
      { above: "", input: "", output: "", cacheRead: "", cacheWrite: "" },
    ]);
  };

  const removeTier = (index: number) => {
    tiers.update((prev) => prev.filter((_, at) => at !== index));
  };

  const updateHeader = (index: number, patch: Partial<ModelHeaderView>) => {
    headers.update((prev) =>
      prev.map((header, at) => (at === index ? { ...header, ...patch } : header)),
    );
  };

  const priceValid = () => {
    const base = [priceInput(), priceOutput(), priceCacheRead(), priceCacheWrite()]
      .map(parsePrice)
      .every((value) => value !== "invalid");
    const hourly = parsePrice(priceCacheWrite1h());
    const tierValues = tiers().every((tier) => {
      const above = parseTokens(tier.above);
      return (
        above !== "invalid" &&
        above !== null &&
        [tier.input, tier.output, tier.cacheRead, tier.cacheWrite]
          .map(parsePrice)
          .every((value) => value !== "invalid")
      );
    });
    return base && hourly !== "invalid" && tierValues;
  };

  const headersValid = () =>
    headers().every((header) => {
      const name = header.name.trim();
      const value = header.value.trim();
      return (name === "" && value === "") || (name !== "" && value !== "");
    });

  const modelPrice = (): ModelPriceView | null => {
    const anyPrice = [
      priceInput(),
      priceOutput(),
      priceCacheRead(),
      priceCacheWrite(),
      priceCacheWrite1h(),
    ].some((value) => value.trim() !== "");
    if (!anyPrice && tiers().length === 0) return null;
    const input = parsePrice(priceInput());
    const output = parsePrice(priceOutput());
    const cacheRead = parsePrice(priceCacheRead());
    const cacheWrite = parsePrice(priceCacheWrite());
    if (input === "invalid" || output === "invalid" || cacheRead === "invalid" || cacheWrite === "invalid") {
      return null;
    }
    const hourly = parsePrice(priceCacheWrite1h());
    const parsedTiers = tiers().map((tier) => {
      const above = parseTokens(tier.above);
      const tierInput = parsePrice(tier.input);
      const tierOutput = parsePrice(tier.output);
      const tierCacheRead = parsePrice(tier.cacheRead);
      const tierCacheWrite = parsePrice(tier.cacheWrite);
      if (
        above === "invalid" ||
        above === null ||
        tierInput === "invalid" ||
        tierOutput === "invalid" ||
        tierCacheRead === "invalid" ||
        tierCacheWrite === "invalid"
      ) {
        return null;
      }
      return {
        above,
        input: tierInput,
        output: tierOutput,
        cacheRead: tierCacheRead,
        cacheWrite: tierCacheWrite,
      };
    });
    if (parsedTiers.some((tier) => tier === null)) return null;
    return {
      input,
      output,
      cacheRead,
      cacheWrite,
      cacheWrite1h: hourly === "invalid" ? null : hourly,
      tiers: parsedTiers.filter((tier): tier is NonNullable<typeof tier> => tier !== null),
    };
  };

  const canSave = () => {
    if (!id()) return false;
    if (parseTokens(maxOutput()) === "invalid") return false;
    if (parseTokens(contextWindow()) === "invalid") return false;
    if (!priceValid() || !headersValid()) return false;
    return true;
  };

  const save = () => {
    const model = props.model();
    if (!model || !canSave() || props.busy()) return;
    const tokens = parseTokens(maxOutput());
    const context = parseTokens(contextWindow());
    props.onSave({
      ...model,
      displayName: displayName().trim() || model.id,
      protocol:
        protocol() === INHERIT_PROTOCOL ? null : (protocol() as ProtocolKind),
      images: images(),
      maxOutputTokens: tokens === "invalid" ? null : tokens,
      contextWindow: context === "invalid" ? null : context,
      price: modelPrice(),
      efforts: efforts().length === EFFORTS.length ? null : efforts(),
      fast: fast(),
      callIdPolicy: truncateCallId() ? "truncate-64" : "preserve",
      systemPrompt: systemPrompt().trim() || null,
      headers: headers()
        .map((header) => ({ name: header.name.trim(), value: header.value.trim() }))
        .filter((header) => header.name !== "" && header.value !== ""),
    });
  };

  const protocolItems = () => [
    { value: INHERIT_PROTOCOL, title: t("providers.protocol.inherit") },
    { value: "openai-chat", title: t("providers.protocol.openaiChat") },
    { value: "openai-responses", title: t("providers.protocol.openaiResponses") },
    { value: "anthropic", title: t("providers.protocol.anthropic") },
    { value: "gemini", title: t("providers.protocol.gemini") },
    { value: "system-one", title: t("providers.protocol.systemOne") },
  ];

  const priceHint = t("providers.models.settings.priceHint");

  return (
    <Dialog
      open={props.open}
      title={t("providers.models.settings.title")}
      titleIcon="settings"
      size="xl"
      cancelLabel={t("common.cancel")}
      confirmLabel={t("providers.models.settings.save")}
      confirmLoading={props.busy()}
      confirmDisabled={!canSave() || props.busy()}
      closeOnBackdropPress={false}
      onCancel={props.onCancel}
      onConfirm={save}
    >
      <View class="gap-4">
        <View class="gap-2.5">
          <Text role="header" class="text-sm font-semibold text-foreground">
            {t("providers.models.settings.basic")}
          </Text>
          <View class="flex-row gap-2.5">
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xs text-muted-foreground">
                {t("providers.models.settings.name")}
              </Text>
              <Input
                value={displayName()}
                placeholder={id()}
                testID="model-settings-name"
                autoCorrect={false}
                autoCapitalize="none"
                accessibilityLabel={t("providers.models.settings.name")}
                onChange={({ value }) => displayName.set(value)}
                class={fieldInputClass()}
              />
            </View>
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xs text-muted-foreground">
                {t("providers.models.settings.id")}
              </Text>
              <Input
                value={id()}
                disabled
                accessibilityLabel={t("providers.models.settings.id")}
                class={fieldInputClass()}
              />
            </View>
          </View>
          <SelectField
            label={t("providers.models.settings.protocol")}
            accessibilityLabel={t("providers.models.settings.protocol")}
            testID="model-settings-protocol"
            value={protocol()}
            items={protocolItems()}
            onChange={(value) => protocol.set(value)}
          />
        </View>

        <View class="gap-2.5">
          <Text role="header" class="text-sm font-semibold text-foreground">
            {t("providers.models.settings.capabilities")}
          </Text>
          <View class="flex-row gap-2.5">
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xs text-muted-foreground">
                {t("providers.models.settings.contextWindow")}
              </Text>
              <Input
                value={contextWindow()}
                placeholder="128k"
                testID="model-settings-context"
                keyboardType="numbers-and-punctuation"
                autoCorrect={false}
                autoCapitalize="none"
                accessibilityLabel={t("providers.models.settings.contextWindow")}
                onChange={({ value }) => contextWindow.set(value)}
                class={`${fieldInputClass(parseTokens(contextWindow()) === "invalid")} font-mono tabular-nums`}
              />
            </View>
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xs text-muted-foreground">
                {t("providers.models.settings.maxOutput")}
              </Text>
              <Input
                value={maxOutput()}
                placeholder="32k"
                testID="model-settings-max-output"
                keyboardType="numbers-and-punctuation"
                autoCorrect={false}
                autoCapitalize="none"
                accessibilityLabel={t("providers.models.settings.maxOutput")}
                onChange={({ value }) => maxOutput.set(value)}
                class={`${fieldInputClass(parseTokens(maxOutput()) === "invalid")} font-mono tabular-nums`}
              />
            </View>
          </View>
          <View class="flex-row items-center justify-between gap-3 py-1">
            <Text class="text-sm text-foreground">
              {t("providers.models.settings.images")}
            </Text>
            <Switch
              checked={images()}
              label={t("providers.models.settings.images")}
              testID="model-settings-images"
              onChange={(ev) => images.set(ev.checked)}
            />
          </View>
          <View class="flex-row items-center justify-between gap-3 py-1">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-sm text-foreground">
                {t("providers.models.settings.fast")}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("providers.models.settings.fastHint")}
              </Text>
            </View>
            <Switch
              checked={fast()}
              label={t("providers.models.settings.fast")}
              testID="model-settings-fast"
              onChange={(ev) => fast.set(ev.checked)}
            />
          </View>
          <View class="flex-row items-center justify-between gap-3 py-1">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-sm text-foreground">
                {t("providers.models.settings.truncateCallId")}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("providers.models.settings.truncateCallIdHint")}
              </Text>
            </View>
            <Switch
              checked={truncateCallId()}
              label={t("providers.models.settings.truncateCallId")}
              testID="model-settings-truncate-call-id"
              onChange={(ev) => truncateCallId.set(ev.checked)}
            />
          </View>
          <View class="gap-1.5">
            <Text class="text-xs text-muted-foreground">
              {t("providers.models.settings.efforts")}
            </Text>
            <View class="flex-row flex-wrap gap-1.5">
              {[...EFFORTS].map((effort) => (
                <Chip
                  label={t(`providers.models.settings.effort.${effort}`)}
                  selected={efforts().includes(effort)}
                  testID={`model-settings-effort-${effort}`}
                  onPress={() => toggleEffort(effort)}
                />
              ))}
            </View>
          </View>
        </View>

        <View class="gap-2.5">
          <View class="gap-0.5">
            <Text role="header" class="text-sm font-semibold text-foreground">
              {t("providers.models.settings.price")}
            </Text>
            <Text class="text-xs text-muted-foreground">{priceHint}</Text>
          </View>
          <View class="flex-row flex-wrap gap-2.5">
            <PriceBox label={t("providers.models.settings.priceInput")} value={priceInput()} testID="model-settings-price-input" onChange={priceInput.set} />
            <PriceBox label={t("providers.models.settings.priceOutput")} value={priceOutput()} testID="model-settings-price-output" onChange={priceOutput.set} />
            <PriceBox label={t("providers.models.settings.priceCacheRead")} value={priceCacheRead()} testID="model-settings-price-cache-read" onChange={priceCacheRead.set} />
            <PriceBox label={t("providers.models.settings.priceCacheWrite")} value={priceCacheWrite()} testID="model-settings-price-cache-write" onChange={priceCacheWrite.set} />
            <PriceBox label={t("providers.models.settings.priceCacheWrite1h")} value={priceCacheWrite1h()} testID="model-settings-price-cache-write-1h" onChange={priceCacheWrite1h.set} />
          </View>
          {tiers().map((tier, index) => (
            <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius) border border-border p-2.5">
              <PriceBox label={t("providers.models.settings.tierAbove")} value={tier.above} testID={`model-settings-tier-above-${index}`} onChange={(value) => updateTier(index, { above: value })} />
              <PriceBox label={t("providers.models.settings.priceInput")} value={tier.input} testID={`model-settings-tier-input-${index}`} onChange={(value) => updateTier(index, { input: value })} />
              <PriceBox label={t("providers.models.settings.priceOutput")} value={tier.output} testID={`model-settings-tier-output-${index}`} onChange={(value) => updateTier(index, { output: value })} />
              <PriceBox label={t("providers.models.settings.priceCacheRead")} value={tier.cacheRead} testID={`model-settings-tier-cache-read-${index}`} onChange={(value) => updateTier(index, { cacheRead: value })} />
              <PriceBox label={t("providers.models.settings.priceCacheWrite")} value={tier.cacheWrite} testID={`model-settings-tier-cache-write-${index}`} onChange={(value) => updateTier(index, { cacheWrite: value })} />
              <Button
                variant="ghost"
                size="sm"
                accessibilityLabel={t("providers.models.settings.removeTier")}
                testID={`model-settings-tier-remove-${index}`}
                onPress={() => removeTier(index)}
              >
                <Icon name="trash" size="sm" tone="muted" />
              </Button>
            </View>
          ))}
          <Button
            variant="secondary"
            size="sm"
            label={t("providers.models.settings.addTier")}
            testID="model-settings-tier-add"
            onPress={addTier}
          />
        </View>

        <View class="gap-2.5">
          <Text role="header" class="text-sm font-semibold text-foreground">
            {t("providers.models.settings.systemPrompt")}
          </Text>
          <Input
            value={systemPrompt()}
            placeholder={t("providers.models.settings.systemPromptPlaceholder")}
            testID="model-settings-system-prompt"
            multiline
            autoCorrect={false}
            autoCapitalize="none"
            accessibilityLabel={t("providers.models.settings.systemPrompt")}
            onChange={({ value }) => systemPrompt.set(value)}
            class={`${fieldInputClass()} min-h-20`}
          />
        </View>

        <View class="gap-2.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text role="header" class="text-sm font-semibold text-foreground">
              {t("providers.models.settings.headers")}
            </Text>
            <Button
              variant="secondary"
              size="sm"
              label={t("providers.models.settings.addHeader")}
              testID="model-settings-header-add"
              onPress={() => headers.update((prev) => [...prev, { name: "", value: "" }])}
            />
          </View>
          {headers().map((header, index) => (
            <View class="flex-row items-center gap-2">
              <Input
                value={header.name}
                placeholder={t("providers.models.settings.headerName")}
                testID={`model-settings-header-name-${index}`}
                autoCorrect={false}
                autoCapitalize="none"
                accessibilityLabel={t("providers.models.settings.headerName")}
                onChange={({ value }) => updateHeader(index, { name: value })}
                class={`${fieldInputClass()} min-w-0 flex-1 font-mono`}
              />
              <Input
                value={header.value}
                placeholder={t("providers.models.settings.headerValue")}
                testID={`model-settings-header-value-${index}`}
                autoCorrect={false}
                autoCapitalize="none"
                accessibilityLabel={t("providers.models.settings.headerValue")}
                onChange={({ value }) => updateHeader(index, { value })}
                class={`${fieldInputClass()} min-w-0 flex-1 font-mono`}
              />
              <Button
                variant="ghost"
                size="sm"
                accessibilityLabel={t("providers.models.settings.removeHeader")}
                testID={`model-settings-header-remove-${index}`}
                onPress={() =>
                  headers.update((prev) => prev.filter((_, at) => at !== index))
                }
              >
                <Icon name="trash" size="sm" tone="muted" />
              </Button>
            </View>
          ))}
        </View>

        <View class="flex-row items-center justify-between gap-2">
          <Button
            variant="ghost"
            size="sm"
            label={t("providers.models.settings.restore")}
            testID="model-settings-restore"
            onPress={() => {
              props.onRestore();
              props.onCancel();
            }}
          />
          <Text class="text-xs text-muted-foreground">
            {t("providers.models.settings.staged")}
          </Text>
        </View>
      </View>
    </Dialog>
  );
}