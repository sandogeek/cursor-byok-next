import { Switch as BaseSwitch } from "nsh/base";
import { colorMotion } from "./motion";

/**
 * An on / off control sized to sit on a settings row's center line. The off
 * track is a token of its own: `muted` sits too close to `card` in dark
 * appearance for an off switch to read as a control at all.
 */
export function Switch(props: {
  checked: boolean;
  label: string;
  testID?: string;
  disabled?: boolean;
  onChange: (event: { checked: boolean }) => void;
}) {
  return (
    <BaseSwitch
      checked={props.checked}
      testID={props.testID}
      accessibilityLabel={props.label}
      disabled={props.disabled}
      onChange={props.onChange}
      class={`group flex-row items-center rounded-full disabled:opacity-60 ${colorMotion} focus-visible:ring-2 focus-visible:ring-ring`}
      trackClass={`h-5 w-9 rounded-full bg-switch-track p-0.5 ${colorMotion} group-hover:bg-switch-track-hover checked:bg-primary checked:group-hover:bg-primary-hover disabled:group-hover:bg-switch-track disabled:checked:group-hover:bg-primary`}
      thumbClass={`size-4 rounded-full bg-switch-thumb shadow-sm transition-transform duration-180 ease-soft checked:translate-x-4 motion-reduce:transition-none`}
    />
  );
}
