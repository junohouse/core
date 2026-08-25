import * as SwitchPrimitive from "@radix-ui/react-switch";

/** A boolean, drawn as one. Every "yes/no" in the app used to be its own `<select>` with two
 *  sentences in it or a bare checkbox — neither says "this is on or off" at a glance the way a
 *  switch does. Radix, like the dialogs and popovers already built on it: unstyled, so it takes
 *  the same track-and-thumb CSS every other control here has rather than a theme of its own. */
export function Switch({ checked, onCheckedChange, disabled, label }: {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  /** For screen readers only — a switch with no visible text needs a name. */
  label?: string;
}) {
  return (
    <SwitchPrimitive.Root className="switch" checked={checked} disabled={disabled}
                          aria-label={label} onCheckedChange={onCheckedChange}>
      <SwitchPrimitive.Thumb className="switch-thumb" />
    </SwitchPrimitive.Root>
  );
}
