import type { MemoryApplicability, MemorySubject, Project } from "../../api/types";

const labelWords = (value: string) => value
  .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
  .replace(/[._/-]+/g, " ")
  .trim()
  .replace(/^./, (first) => first.toUpperCase());

/** Turn compact semantic JSON into the sentence fragment people expect to see in a UI. */
export function readableMemoryValue(value: unknown, depth = 0): string {
  if (value == null) return "Not set";
  if (typeof value === "boolean") return value ? "Yes" : "No";
  if (typeof value === "number" || typeof value === "bigint") return String(value);
  if (typeof value === "string") return value || "Empty";
  if (Array.isArray(value)) {
    if (!value.length) return "None";
    return value.map((item) => readableMemoryValue(item, depth + 1)).join(", ");
  }
  if (typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>);
    if (!entries.length) return "None";
    if (depth > 2) return entries.map(([key]) => labelWords(key)).join(", ");
    return entries.map(([key, item]) => `${labelWords(key)}: ${readableMemoryValue(item, depth + 1)}`).join(" · ");
  }
  return String(value);
}

export function memorySubjectLabel(project: Project, subject: MemorySubject): string {
  if (subject.kind === "house") return `House · ${project.house.name || "House"}`;
  if (subject.kind === "person") return `Person · ${subject.id}`;
  if (subject.kind === "room") {
    return `Room · ${project.rooms.find((room) => room.id === subject.id)?.title ?? `#${subject.id}`}`;
  }
  if (subject.kind === "device") {
    return `Device · ${project.devices.find((device) => device.id === subject.id)?.name ?? `#${subject.id}`}`;
  }
  return `Scene · ${project.scenes.find((scene) => scene.id === subject.id)?.title ?? `#${subject.id}`}`;
}

export function memoryApplicabilityLabel(item: MemoryApplicability): string {
  const target = [item.tool, item.command, item.field]
    .filter((value): value is string => Boolean(value))
    .map(labelWords)
    .join(" → ");
  const timing = [
    item.dayparts?.length ? item.dayparts.map(labelWords).join(", ") : "",
    item.time_range ? `${item.time_range[0]}–${item.time_range[1]}` : "",
  ].filter(Boolean).join(" · ");
  return [target || "Any relevant action", timing].filter(Boolean).join(" · ");
}

export function memorySourceLabel(source: "explicit" | "inferred" | "manual"): string {
  if (source === "explicit") return "Explicitly stated";
  if (source === "inferred") return "Inferred by Juno";
  return "Added manually";
}
