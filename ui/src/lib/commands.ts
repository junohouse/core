/** Serialize a control-panel command with the binding's stable identity.
 *
 * Bridge imports routinely produce one group named `Lights` in every room. The properties panel
 * already holds the exact binding the installer opened, so resolving its display name again can
 * only lose information and turn an ordinary click into an ambiguity. Spoken/AI commands still
 * use the name resolver; direct UI controls always address the binding they render.
 */
export function deviceCommandArguments(
  binding: { id: number },
  command: string,
  args: Record<string, unknown> = {},
) {
  return { device: String(binding.id), command, args };
}
