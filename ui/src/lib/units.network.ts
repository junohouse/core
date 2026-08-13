/** Byte counts, durations and uptimes, as a person would say them.
 *
 *  Here rather than inline because each one has a plausible-looking wrong answer: a byte count
 *  that says GB when it means GiB, a duration that says "1 days", a timestamp in seconds
 *  rendered as if it were milliseconds and landing in 1970.
 */

/** Binary units, because every source feeding this reports binary. Calling 1024³ a "GB" is the
 *  mislabel that makes a 16GB machine look like it has 17.2 of something. */
export function bytes(n: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${value} B` : `${value.toFixed(1)} ${units[unit]}`;
}

/** Uptime is read to answer "did it restart last night", so days and hours matter and seconds
 *  never do. Below a minute it says so rather than rounding to "0m", which reads as broken. */
export function uptime(seconds: number): string {
  if (seconds < 60) return "under a minute";
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  return `${minutes}m`;
}

/** Unix **seconds** to "3 minutes ago". Everything on the wire here is seconds — the controller,
 *  the scanner and the sampler all agree — and `new Date(n)` takes milliseconds. Getting that
 *  backwards puts every timestamp in January 1970 and looks like a data problem. */
export function ago(unixSeconds: number): string {
  if (!unixSeconds) return "never";
  const seconds = Math.max(0, Math.floor(Date.now() / 1000) - unixSeconds);
  if (seconds < 45) return "just now";
  if (seconds < 5400) return `${Math.round(seconds / 60)} min ago`;
  if (seconds < 172800) return `${Math.round(seconds / 3600)} hours ago`;
  return `${Math.round(seconds / 86400)} days ago`;
}

/** What a device's open ports say it offers, in the words an integrator uses. */
export function offers(ports: number[]): string {
  const parts: string[] = [];
  if (ports.includes(443) || ports.includes(80)) parts.push("web UI");
  if (ports.includes(22)) parts.push("SSH");
  if (ports.includes(23)) parts.push("telnet");
  return parts.join(", ") || "no known service";
}
