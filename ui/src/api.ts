/** Everything the configurator knows about the controller. */

export type Command = {
  name: string;
  /** `set_level(level=0-100,ramp_ms?)` — empty parens mean it takes nothing. */
  signature: string;
};

export type Binding = {
  id: number;
  name: string;
  kind: string;
  state: string;
  commands: Command[];
  room: string | null;
};

export type Device = {
  id: number;
  name: string;
  driver_id: string;
  properties: Record<string, unknown>;
  bindings: Binding[];
};

export type Room = {
  id: number;
  key: string;
  title: string;
  floor: string;
  aliases: string[];
  description: string;
  notes: string[];
  bindings: number[];
};

export type Driver = {
  driver_id: string;
  name: string;
  manufacturer: string;
  version: string;
  runtime: string;
  proxies: string[];
  origin: string;
  devices: number;
  readme: string | null;
};

export type Automation = {
  id: number;
  name: string;
  enabled: boolean;
  summary: string;
  runs: number;
  last_run: string | null;
  created_by: string;
};

export type Found = { found: string; kind: string; address: string; driver: string };

export type Proxy = { name: string; title: string; category: string; commands: string[] };

export type Project = {
  rooms: Room[];
  devices: Device[];
  drivers: Driver[];
  automations: Automation[];
  discovered: Found[];
  proxies: Proxy[];
};

async function json<T>(path: string, init?: RequestInit): Promise<T> {
  const r = await fetch(path, init);
  if (!r.ok) throw new Error(`${path}: ${r.status}`);
  return r.json() as Promise<T>;
}

export const api = {
  project: () => json<Project>("/project"),

  /** Every command the assistant can issue also works from here — one gate, not two. */
  call: (name: string, args: unknown, room?: string) =>
    json<Record<string, unknown>>("/call", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, arguments: args, room }),
    }),

  installDriver: (path: string) =>
    json<Record<string, unknown>>("/drivers/install", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ path, origin: "sideloaded" }),
    }),

  removeDriver: (driver_id: string) =>
    json<Record<string, unknown>>("/drivers/remove", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ driver_id }),
    }),

  addRoom: (title: string) =>
    json<Record<string, unknown>>("/room", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ title }),
    }),

  simulate: (device: number, sensor_id: string, detected: boolean) =>
    json<Record<string, unknown>>("/simulate", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, sensor_id, detected }),
    }),
};
