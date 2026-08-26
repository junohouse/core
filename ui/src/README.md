# The configurator, by folder

Three pages, some shared parts, and no framework between them. Where a thing lives says what it
is allowed to know:

```
main.tsx          mounts App and loads the stylesheets, in order
App.tsx           the shell: which page is showing, the project poll, the status bar

api/              the controller
  types.ts          every shape it answers with
  client.ts         every call this app makes
  index.ts          import from here: `import { api, type Device } from "../api"`

lib/              things that are not React
  doc.ts            the automation document — mirrors core/src/automation.rs
  import.ts         a drawing somebody was handed: a DXF, a plan, a room capture
  links.ts          a button link: what one is, how it reads back, what it is written as
  project.ts        the questions every pane asks of a project (which room, which device…)
  layout.ts         where a box goes when nobody has said where it goes
  plan.ts           the floorplan's geometry, and every bound core refuses a drawing for
  place.ts          where a device probably is, until somebody drags it and says
  snap.ts           what the pointer really meant, and which wall an opening is on
  scene.ts          a scene composed by hand, and what puts the room back afterwards
  units.ts          meters in, centimeters or feet and inches out
  color.ts          kelvin, and the colors this house already uses
  dragsel.ts        what a drag out of the device tree carries
  ui.ts             cx, toggleIn, usePoll, activate
  *.check.ts        run by `npm run check` — these have no DOM and are tested

components/       used by both pages
  Dialogs.tsx       Tip, and ask/confirm as real dialogs
  ContextMenu.tsx   the right-click menu
  Tabs.tsx          a tab strip, four of which used to be written out by hand
  fields.tsx        Segmented, LevelField, ColorField
  widgets.tsx       one control per contract parameter — System Design and the lighting layer
  icons.tsx         an icon per device class and per kind of room
  CodeEditor.tsx    Monaco — loaded lazily, it is most of this app's weight
  Markdown.tsx      third-party markdown, sanitised
  PackageDropZone.tsx  drop a .junodrv anywhere

pages/design/     System Design — the tree, the properties, the catalog
  SystemDesign.tsx  the three panes, the selection, the context menu, the wizard
  SystemTree.tsx    the house as rows
  tree.ts           how the tree is divided up and in what order its rows appear
  ItemsBrowser.tsx  the catalog and its filters
  Discovery.tsx     what is on the network
  SetupWizard.tsx   whatever a driver's own setup flow returns
  AdapterTab.tsx    a whole foreign system behind a child process
  properties/       one pane per kind of selection
  controls/         control surfaces, generated from the proxy contract (widgets.tsx moved up)
  connections/      the wiring canvas — see below

pages/design/connections/
  ConnectionsGraph.tsx  state, gestures and the canvas itself
  build.ts          project + wiring → boxes and lines
  scope.ts          who belongs on a drawing, and what can join what
  edits.ts          what a gesture writes back
  sockets.ts        what a box is made of, and what can join what
  handles.ts        the ids React Flow carries, and how to read them back
  nodes.tsx         the three kinds of box
  Palette.tsx       what you can drag onto the canvas
  SocketPicker.tsx  the same set, written out, for a keyboard
  LinkSettings.tsx  what a line carries

pages/automations/  Automations — rules, and what the house has noticed
  AutomationsPage.tsx  the list and the suggestions
  RuleEditor.tsx    the three zones, drag and drop, and the code pane
  RuleNodes.tsx     one row of a rule
  DeviceTree.tsx    the house, to drag out of
  TriggerPicker.tsx what starts a rule
  Suggestions.tsx   what was noticed, and what is waiting to be reviewed
  conditions.ts     list and condition-tree surgery
  bindings.ts       what a binding's keys are called and what type they are

pages/plan/       Floorplan — the drawing board
  FloorplanPage.tsx the document, the gestures, undo, and the debounced save
  Canvas.tsx        the one `<svg viewBox>` in meters; the only file here that knows a pixel
  draw.tsx          the ink: rooms, openings, stairs, dimension chains, lit fixtures
  Tools.tsx         the tool strip, the numeric field, the page size, the floor selector
  Inspector.tsx     every parameter of the selection, as a real form field
  Import.tsx        reading a drawing in — layers, units, and what it would make
  Lighting.tsx      the other layer of the same canvas: set the fixtures, keep it as a scene

styles/           one file per area, loaded base-first by main.tsx
```

Two rules worth keeping:

- **A page never imports from another page.** Anything two pages need moves to `lib/` or
  `components/` — that is what those folders are for.
- **`lib/` holds no components.** The modules with a `check.ts` beside them touch no DOM at all,
  which is what makes them runnable under node — that is why those checks exist.
