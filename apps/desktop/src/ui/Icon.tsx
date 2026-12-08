import { Image, token } from "nsh";
import { ICON_DATA, type IconName } from "./icons.generated";

export type { IconName };

export type IconSize = "xs" | "sm" | "md" | "lg" | "xl";

export type IconTone =
  | "foreground"
  | "muted"
  | "card"
  | "sidebar"
  | "sidebarActive"
  | "destructive"
  | "primary"
  | "primaryForeground"
  | "success"
  | "warning";

const ICON_SIZES: Record<IconSize, number> = {
  xs: 12,
  sm: 14,
  md: 16,
  lg: 18,
  xl: 20,
};

function resolveTone(tone: IconTone) {
  switch (tone) {
    case "foreground":
      return token("foreground");
    case "muted":
      return token("muted-foreground");
    case "card":
      return token("card-foreground");
    case "sidebar":
      return token("sidebar-foreground");
    case "sidebarActive":
      return token("sidebar-accent-foreground");
    case "destructive":
      return token("destructive");
    case "primary":
      return token("primary");
    case "primaryForeground":
      return token("primary-foreground");
    case "success":
      return token("success");
    case "warning":
      return token("warning");
  }
}

export function Icon(props: { name: IconName; size?: IconSize; tone?: IconTone }) {
  const px = () => ICON_SIZES[props.size ?? "md"];
  return (
    <Image
      src={ICON_DATA[props.name]}
      fadeDuration={0}
      accessibilityElementsHidden
      importantForAccessibility="no"
      class="shrink-0"
      style={{
        width: px(),
        height: px(),
        objectFit: "contain",
        tintColor: resolveTone(props.tone ?? "foreground"),
      }}
    />
  );
}
