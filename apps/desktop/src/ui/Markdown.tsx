import { TextView } from "nsh/base";

/**
 * Release notes and other app-authored Markdown, drawn with the theme's
 * tokens. Links open outside the app under the `openUrl` capability.
 */
export function Markdown(props: { source: string; class?: string }) {
  return (
    <TextView
      markdown={props.source}
      selectable
      links="open"
      codeBlockActions={[{ id: "copy" }]}
      class={props.class ?? "gap-3 text-sm text-foreground"}
      classes={{
        heading: "font-semibold text-foreground first:mt-0",
        heading1: "text-lg mt-4",
        heading2: "text-base mt-3",
        heading3: "text-sm mt-3",
        paragraph: "text-sm text-foreground",
        link: "text-primary underline",
        code: "rounded-(--radius) bg-muted px-1 font-mono text-xs",
        codeBlock: "rounded-(--radius) bg-code",
        blockquote: "border-l-2 border-border pl-3 text-muted-foreground",
        list: "gap-1",
      }}
    />
  );
}
