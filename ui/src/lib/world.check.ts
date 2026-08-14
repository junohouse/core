import assert from "node:assert/strict";
import { coveragePolygon, dragCoverage, dragMicrophoneUsbHeading, dragSpaceCorner, effectiveLightPose, floorView, furnitureArtKind,
  furnitureColor, furnitureName, lightColor, lightLevel, originAlignedToConnector, sensorActive,
  spatialDeviceKind, poseAppearsOnFloor, pointBetweenFloors, poseOnFloor, microphoneUsbPoint,
  MICROPHONE_RANGE_METRES } from "./world.ts";
import type { DevicePose, MicrophonePose, WorldFloor } from "../api/types.ts";

const cone: DevicePose = {
  floor_id: "ground", x: 0, y: 0, mount: "wall", height: 2.2, heading_deg: 0,
  coverage: { kind: "cone", range: 4, beam_deg: 90 },
};

assert.equal(spatialDeviceKind({ kind: "light" }), "light");
assert.equal(spatialDeviceKind({ kind: "occupancy_sensor" }), "sensor");
assert.equal(lightLevel({ values: { on: true, level: 0, brightness: 56 } }), 56);
assert.equal(lightLevel({ values: { on: false, brightness: 100 } }), 0);
assert.equal(effectiveLightPose(cone, 25).coverage.range, 2,
  "inverse-square falloff makes a quarter-bright light reach half as far");
assert.equal(sensorActive({ values: { detected: true } }), true);
assert.match(lightColor({ values: { kelvin: 2200 } }), /^rgb\(/);
assert.equal(poseAppearsOnFloor({ ...cone, additional_floor_ids: ["upper"] }, "ground"), true);
assert.equal(poseAppearsOnFloor({ ...cone, additional_floor_ids: ["upper"] }, "upper"), true);
assert.equal(poseAppearsOnFloor({ ...cone, additional_floor_ids: ["upper"] }, "basement"), false);

const groundFrame: WorldFloor = { id: "ground", name: "Ground", origin: { x: 0, y: 0 },
  heading_deg: 0, elevation: 0, width: 10, depth: 10, ceiling_height: 2.6,
  spaces: [], boundaries: [], connectors: [], furniture: [], columns: [], guides: [], measurements: [],
  annotations: [], text_annotations: [], entourage: [], groups: [] };
const upperFrame: WorldFloor = { ...groundFrame, id: "upper", name: "Upper",
  origin: { x: 8.5, y: 1.66 }, heading_deg: 90 };
const upperPoint = pointBetweenFloors({ x: 6, y: 3.41 }, groundFrame, upperFrame);
assert.ok(Math.abs(upperPoint.x - 1.75) < .0001 && Math.abs(upperPoint.y - 2.5) < .0001,
  "floor origins and rotations preserve one physical position");
const crossFloorPose = poseOnFloor({ ...cone, floor_id: "upper", x: 1.75, y: 2.5,
  additional_floor_ids: ["ground"] }, [groundFrame, upperFrame], "ground");
assert.ok(crossFloorPose && Math.abs(crossFloorPose.x - 6) < .0001 && Math.abs(crossFloorPose.y - 3.41) < .0001);

const pointed = dragCoverage(cone, { x: 3, y: 4 }, "range");
assert.equal(pointed.coverage.range, 5);
assert.ok(Math.abs(pointed.heading_deg - 53.130102) < 0.0001);

const widened = dragCoverage(cone, { x: 2, y: 2 }, "edge");
assert.ok(Math.abs(widened.coverage.range - Math.sqrt(8)) < 0.0001);
assert.equal(widened.coverage.beam_deg, 90);
assert.equal(widened.heading_deg, 0);

const omni: DevicePose = { ...cone, heading_deg: 37, coverage: { kind: "omni", range: 2, beam_deg: 100 } };
const resized = dragCoverage(omni, { x: 100, y: 0 }, "range");
assert.equal(resized.coverage.range, 80);
assert.equal(resized.heading_deg, 37);

const microphone: MicrophonePose = {
  floor_id: "ground", x: 2, y: 3, height: .8, usb_heading_deg: 0,
};
assert.equal(MICROPHONE_RANGE_METRES, 5, "the world model shows the ReSpeaker's nominal pickup radius");
assert.deepEqual(microphoneUsbPoint(microphone), { x: 2.8, y: 3 },
  "the USB reference handle starts along the array zero-degree axis");
assert.ok(Math.abs(dragMicrophoneUsbHeading(microphone, { x: 2, y: 2 }).usb_heading_deg - 270) < .0001,
  "dragging the USB handle above the array persists the matching local beam heading");

assert.equal(furnitureArtKind("Dining Table"), "dining_table");
assert.equal(furnitureArtKind("tumble-dryer"), "washer_dryer");
assert.equal(furnitureArtKind("WC"), "toilet");
assert.equal(furnitureArtKind("Storage"), "storage");
assert.equal(furnitureArtKind("bed_queen"), "bed_queen", "OpenPlan3D catalogue ids are preserved exactly");
assert.equal(furnitureColor("sofa"), "#a78bfa");
assert.equal(furnitureColor("sofa", "#123456"), "#123456", "saved item colours override the catalogue");
assert.equal(furnitureName("bed_queen"), "Queen Bed");
assert.equal(furnitureName("reading chair"), "Reading Chair", "a user rename is not replaced by the catalogue label");

const room = [{ x: 1, y: 1 }, { x: 4, y: 1 }, { x: 4, y: 3 }, { x: 1, y: 3 }];
assert.deepEqual(dragSpaceCorner(room, 0, { x: .25, y: .5 }), [
  { x: .25, y: .5 }, { x: 4, y: .5 }, { x: 4, y: 3 }, { x: .25, y: 3 },
], "a dragged room corner resizes both adjoining sides");
assert.deepEqual(dragSpaceCorner(room, 0, { x: 9, y: 9 }), [
  { x: 3.75, y: 2.75 }, { x: 4, y: 2.75 }, { x: 4, y: 3 }, { x: 3.75, y: 3 },
], "a corner cannot cross the opposite corner and invert the room");

const polygon = [{ x: 0, y: 0 }, { x: 3, y: 0 }, { x: 2, y: 1 }, { x: 3, y: 3 }, { x: 0, y: 3 }];
assert.deepEqual(dragSpaceCorner(polygon, 2, { x: 2.5, y: 1.5 })[2], { x: 2.5, y: 1.5 },
  "an imported polygon exposes its real vertices rather than becoming a rectangle");

const floor: WorldFloor = {
  id: "ground", name: "Ground", elevation: 0, origin: { x: 0, y: 0 }, heading_deg: 0,
  width: 10, depth: 10, ceiling_height: 2.6, spaces: [], connectors: [], furniture: [],
  columns: [], guides: [], measurements: [], annotations: [], text_annotations: [], entourage: [], groups: [],
  boundaries: [{
    id: "divider", start: { x: 2, y: 0 }, end: { x: 2, y: 10 }, kind: "wall",
    height: 2.6, thickness: .15, color: "", texture: "", interior_color: "",
    interior_texture: "", exterior_color: "", exterior_texture: "", openings: [],
  }],
};
const light: DevicePose = {
  floor_id: "ground", x: 1, y: 5, mount: "ceiling", height: 2.4, heading_deg: 0,
  coverage: { kind: "omni", range: 5, beam_deg: 360 },
};
assert.ok(Math.abs(coveragePolygon(light, floor)[0].x - 2) < .0001,
  "the ray facing a wall stops at the wall");
const archwayFloor = {
  ...floor,
  boundaries: [{ ...floor.boundaries[0], openings: [{
    id: "arch", kind: "archway" as const, at: 4, width: 2, style: "", height: 2.2,
    sill_height: 0, swing: "", flip_side: false,
  }] }],
};
assert.ok(Math.abs(coveragePolygon(light, archwayFloor)[0].x - 6) < .0001,
  "only the ray through the archway keeps its configured range");

const upper = { ...floor, id: "upper", heading_deg: 90, origin: { x: 0, y: 0 } };
const rotatedView = floorView({ ...upper, width: 10, depth: 6 });
assert.equal(rotatedView.width, 6);
assert.equal(rotatedView.depth, 10);
assert.deepEqual(rotatedView.toView({ x: 2, y: 3 }), { x: 3, y: 2 });
assert.deepEqual(rotatedView.toLocal({ x: 3, y: 2 }), { x: 2, y: 3 });
const lowerStair = { id: "up", kind: "stairs" as const, rect: { x: 4, y: 4, w: 2, h: 2 },
  heading_deg: 0, riser_count: 14, direction: "up", style: "straight" };
const upperStair = { ...lowerStair, id: "down", rect: { x: 1, y: 2, w: 2, h: 2 } };
assert.deepEqual(originAlignedToConnector(floor, lowerStair, upper, upperStair), { x: 8, y: 3 });

console.log("world checks passed");
