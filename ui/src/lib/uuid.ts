type RandomBytes = (bytes: Uint8Array) => Uint8Array;

/**
 * Generate a UUID in both secure and non-secure browser contexts.
 *
 * `crypto.randomUUID` is deliberately unavailable when the configurator is opened over plain
 * HTTP on a LAN or Tailscale hostname. `crypto.getRandomValues` remains available there, so use
 * it to construct a standards-shaped v4 UUID instead of letting the page crash during render.
 */
export function browserUuid(
  randomUuid: (() => string) | null | undefined = globalThis.crypto.randomUUID?.bind(globalThis.crypto),
  randomBytes: RandomBytes = (bytes) => globalThis.crypto.getRandomValues(bytes),
): string {
  if (randomUuid) return randomUuid();

  const bytes = randomBytes(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0"));
  return `${hex.slice(0, 4).join("")}-${hex.slice(4, 6).join("")}-${hex.slice(6, 8).join("")}-${hex.slice(8, 10).join("")}-${hex.slice(10).join("")}`;
}
