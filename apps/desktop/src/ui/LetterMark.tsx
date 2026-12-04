import { Text, View } from "nsh";

const TILES = [
  "bg-primary",
  "bg-success",
  "bg-warning",
  "bg-secondary",
  "bg-accent",
] as const;

function lettersOf(name: string): string {
  const words = name
    .split(/[^\p{L}\p{N}]+/u)
    .map((word) => word.trim())
    .filter(Boolean);
  const first = [...(words[0] ?? "?")];
  const lead = first[0] ?? "?";
  if (/[\u3400-\u9fff\u3040-\u30ff\uac00-\ud7af]/.test(lead)) {
    return lead;
  }
  if (words.length > 1) {
    const second = [...words[1]][0] ?? "";
    return `${lead}${second}`.toUpperCase();
  }
  if (first.length > 1) {
    return `${lead.toUpperCase()}${first[1]?.toLowerCase() ?? ""}`;
  }
  return lead.toUpperCase();
}

function hueIndex(name: string): number {
  let hash = 2166136261;
  for (const char of name) {
    hash ^= char.codePointAt(0) ?? 0;
    hash = Math.imul(hash, 16777619);
  }
  return Math.abs(hash) % TILES.length;
}

/**
 * Magpie's letter icon: the name's first letters on a coloured tile.
 * Colour is data derived from the name, picked from theme roles.
 */
export function LetterMark(props: { name: string; size?: number }) {
  const size = () => props.size ?? 32;
  const source = () => props.name.trim() || "?";
  const mark = () => lettersOf(source());
  const tile = () => TILES[hueIndex(source())] ?? TILES[0];
  const lightText = () => tile() !== "bg-secondary" && tile() !== "bg-accent";
  return (
    <View
      class={`shrink-0 items-center justify-center rounded-(--radius) ${tile()}`}
      style={{ width: size(), height: size() }}
    >
      <Text
        class={`text-xs font-semibold ${
          lightText() ? "text-primary-foreground" : "text-secondary-foreground"
        }`}
      >
        {mark()}
      </Text>
    </View>
  );
}
