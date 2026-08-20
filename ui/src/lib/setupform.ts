/** The answers a setup form starts with.
 *
 *  A field's `default` is something the driver already knows — the address a television was
 *  found at, handed to the flow by the survey. It has to end up in the answers and not only on
 *  screen: what the wizard submits is the answers object, so a default that was merely
 *  displayed reached the driver as nothing and the flow asked again for what it had just been
 *  given.
 *
 *  Anything already answered wins, so this cannot overwrite typing.
 */
export function withDefaults(
  fields: { name: string; default?: unknown }[],
  answered: Record<string, string>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const field of fields) {
    if (field.default === undefined || field.default === null) continue;
    if (answered[field.name] !== undefined) continue;
    out[field.name] = String(field.default);
  }
  return { ...out, ...answered };
}
