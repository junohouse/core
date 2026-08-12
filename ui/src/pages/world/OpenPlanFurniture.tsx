import type { SVGProps } from "react";
import type { FurnitureArtKind } from "../../lib/world";

/* Architectural top-down symbols adapted from OpenPlan3D's furnitureIcons.ts.
 * OpenPlan3D is Copyright (c) 2026 theLodgeStudio and licensed under MIT.
 * Geometry is normalized to the item's editable width/depth in Juno. */

const Rect = ({ className = "op-base", ...props }: SVGProps<SVGRectElement>) => <rect className={className} {...props} />;
const Circle = ({ className = "op-base", ...props }: SVGProps<SVGCircleElement>) => <circle className={className} {...props} />;
const Ellipse = ({ className = "op-base", ...props }: SVGProps<SVGEllipseElement>) => <ellipse className={className} {...props} />;
const Line = (props: SVGProps<SVGLineElement>) => <line className="op-line" {...props} />;
const Path = ({ className = "op-line", ...props }: SVGProps<SVGPathElement>) => <path className={className} {...props} />;

export function OpenPlanFurniture({ kind, width, depth }: { kind: FurnitureArtKind; width: number; depth: number }) {
  const transform = `scale(${width} ${depth})`;
  return <g className="world-furniture-art openplan-furniture" transform={transform}>
    <OpenPlanFurnitureShape kind={kind} />
  </g>;
}

function OpenPlanFurnitureShape({ kind }: { kind: FurnitureArtKind }) {
  if (kind === "sofa" || kind === "loveseat") {
    const arm = kind === "loveseat" ? .14 : .12;
    const cushions = kind === "loveseat" ? 2 : 3;
    return <>
      <Rect x="-.5" y="-.5" width="1" height=".25" rx=".04" />
      <Rect className="op-tint-40" x={-.5 + arm} y="-.25" width={1 - arm * 2} height=".75" rx=".035" />
      <Rect className="op-tint-80" x="-.5" y="-.25" width={arm} height=".75" rx=".025" />
      <Rect className="op-tint-80" x={.5 - arm} y="-.25" width={arm} height=".75" rx=".025" />
      {Array.from({ length: cushions - 1 }, (_, index) => {
        const x = -.5 + arm + (1 - arm * 2) * (index + 1) / cushions;
        return <Line key={x} x1={x} y1="-.22" x2={x} y2=".47" />;
      })}
    </>;
  }
  if (kind === "chair") return <>
    <Rect x="-.5" y="-.5" width="1" height=".2" rx=".045" />
    <Rect className="op-tint-40" x="-.35" y="-.3" width=".7" height=".8" rx=".035" />
    <Rect className="op-tint-80" x="-.5" y="-.3" width=".15" height=".7" rx=".025" />
    <Rect className="op-tint-80" x=".35" y="-.3" width=".15" height=".7" rx=".025" />
  </>;
  if (["coffee_table", "dining_table", "side_table", "table", "counter", "bench_outdoor"].includes(kind)) {
    return <Rect x="-.5" y="-.5" width="1" height="1" rx={kind === "dining_table" ? ".055" : ".035"} />;
  }
  if (kind === "bed_queen" || kind === "bed_twin") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".04" />
    <Rect className="op-solid" x="-.5" y="-.5" width="1" height=".08" rx=".025" />
    <Rect className="op-white-90" x="-.44" y="-.4" width=".38" height=".15" rx=".04" />
    <Rect className="op-white-90" x=".06" y="-.4" width=".38" height=".15" rx=".04" />
    <Line x1="-.47" y1=".05" x2=".47" y2=".05" />
  </>;
  if (kind === "nightstand") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".035" />
    <Line x1="-.44" y1="0" x2=".44" y2="0" />
    <Circle cx="0" cy="-.25" r=".055" /><Circle cx="0" cy=".25" r=".055" />
  </>;
  if (kind === "dresser") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    {[-.25, 0, .25].map((y) => <Line key={y} x1="-.47" y1={y} x2=".47" y2={y} />)}
    {[-.375, -.125, .125, .375].map((y) => <Circle key={y} cx="0" cy={y} r=".035" />)}
  </>;
  if (kind === "wardrobe" || kind === "storage") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Line x1="0" y1="-.47" x2="0" y2=".47" />
    {kind === "storage" && <Line x1="-.47" y1="0" x2=".47" y2="0" />}
    <Circle cx="-.08" cy={kind === "storage" ? "-.25" : "0"} r=".025" />
    <Circle cx=".08" cy={kind === "storage" ? "-.25" : "0"} r=".025" />
  </>;
  if (kind === "toilet") return <>
    <Rect x="-.4" y="-.5" width=".8" height=".3" rx=".035" />
    <Ellipse className="op-white-90" cx="0" cy=".15" rx=".42" ry=".34" />
    <Ellipse className="op-none" cx="0" cy=".17" rx=".29" ry=".24" />
  </>;
  if (kind === "bathtub") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".09" />
    <Rect className="op-white-60" x="-.46" y="-.46" width=".92" height=".92" rx=".075" />
    <Circle cx=".3" cy="0" r=".025" />
    <Circle className="op-none" cx="-.35" cy="0" r=".04" />
  </>;
  if (kind === "shower") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".055" />
    <Circle className="op-none" cx="0" cy="0" r=".04" />
    <Circle className="op-none" cx="-.36" cy="-.36" r=".055" />
    {[1, 2, 3].map((n) => <Circle key={n} cx={-.36 + n * .06} cy={-.36 + n * .06} r=".012" />)}
  </>;
  if (kind === "sink_k" || kind === "sink_b") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".04" />
    <Ellipse className="op-white-80" cx="0" cy=".05" rx=".35" ry=".35" />
    <Circle cx="0" cy="-.3" r=".025" />
  </>;
  if (kind === "stove") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    {[[-.2, -.2], [.2, -.2], [-.2, .2], [.2, .2]].map(([x, y]) => <g key={`${x}-${y}`}>
      <Circle className="op-none" cx={x} cy={y} r=".16" /><Circle className="op-none" cx={x} cy={y} r=".08" />
    </g>)}
  </>;
  if (kind === "fridge") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Line x1="-.47" y1="-.1" x2=".47" y2="-.1" />
    <Line x1=".3" y1="-.35" x2=".3" y2="-.15" /><Line x1=".3" y1=".05" x2=".3" y2=".35" />
  </>;
  if (kind === "dishwasher") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Line x1="-.25" y1="-.3" x2=".25" y2="-.3" />
  </>;
  if (kind === "oven") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Rect className="op-dark-20" x="-.3" y="-.2" width=".6" height=".5" rx=".025" />
    <Line x1="-.25" y1="-.3" x2=".25" y2="-.3" />
  </>;
  if (kind === "washer_dryer") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Circle className="op-none" cx="0" cy=".05" r=".3" /><Circle className="op-none" cx="0" cy=".05" r=".18" />
    <Line x1="-.4" y1="-.3" x2=".4" y2="-.3" />
  </>;
  if (kind === "desk") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Rect className="op-none op-faint-stroke" x="-.25" y="-.05" width=".5" height=".2" rx=".015" />
  </>;
  if (kind === "office_chair") return <>
    <Circle cx="0" cy="0" r=".45" />
    <Path d="M -.29 -.21 A .38 .38 0 0 1 .29 -.21" />
  </>;
  if (kind === "dining_chair") return <>
    <Rect className="op-tint-40" x="-.5" y="-.3" width="1" height=".8" rx=".025" />
    <Rect className="op-tint-80" x="-.5" y="-.5" width="1" height=".2" rx=".025" />
  </>;
  if (kind === "bookshelf") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".015" />
    {[-.25, 0, .25].map((x) => <Line key={x} x1={x} y1="-.47" x2={x} y2=".47" />)}
  </>;
  if (kind === "tv_stand") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Line className="op-strong-line" x1="-.4" y1="-.35" x2=".4" y2="-.35" />
  </>;
  if (kind === "fireplace") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".035" />
    <Rect className="op-dark-25" x="-.35" y="-.1" width=".7" height=".5" rx=".025" />
    <Path className="op-flame" d="M -.1 .3 Q 0 -.05 .1 .3 Z" />
  </>;
  if (kind === "television") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".015" />
    <Rect className="op-dark-20 no-stroke" x="-.45" y="-.3" width=".9" height=".6" rx=".01" />
    <Line className="op-strong-line" x1="-.15" y1=".4" x2=".15" y2=".4" />
  </>;
  if (kind === "rug" || kind === "runner_rug") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".04" />
    <Rect className="op-none op-strong-stroke" x="-.46" y="-.46" width=".92" height=".92" rx=".035" />
    {[-.25, 0, .25].map((y) => <Line key={y} x1="-.42" y1={y} x2=".42" y2={y} />)}
  </>;
  if (kind === "round_rug") return <>
    <Ellipse cx="0" cy="0" rx=".5" ry=".5" />
    <Ellipse className="op-none op-strong-stroke" cx="0" cy="0" rx=".43" ry=".43" />
  </>;
  if (kind === "potted_plant" || kind === "floor_plant" || kind === "hanging_plant") return <>
    <Path className="op-pot" d="M -.3 .1 L .3 .1 L .25 .45 L -.25 .45 Z" />
    <Circle className="op-tint-90" cx="0" cy="-.1" r=".4" />
  </>;
  if (kind === "curtain" || kind === "sheer_curtain") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".015" />
    {[-.3, -.1, .1, .3].map((x) => <Line key={x} x1={x} y1="-.47" x2={x} y2=".47" />)}
  </>;
  if (kind === "wall_art") return <>
    <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Rect className="op-white-80" x="-.44" y="-.44" width=".88" height=".88" rx=".015" />
    <Rect className="op-tint-40 no-stroke" x="-.4" y="-.4" width=".8" height=".8" />
  </>;
  if (kind === "mirror") return <>
    <Rect className="op-mirror" x="-.5" y="-.5" width="1" height="1" rx=".025" />
    <Line className="op-reflection" x1="-.2" y1="-.3" x2="-.1" y2=".3" />
  </>;
  if (kind === "clock") return <>
    <Circle cx="0" cy="0" r=".45" /><Line x1="0" y1="0" x2="0" y2="-.27" /><Line x1="0" y1="0" x2=".18" y2="0" />
  </>;
  if (["ceiling_light", "recessed_light", "floor_lamp", "table_lamp", "pendant_light", "chandelier"].includes(kind)) {
    return <>
      <Circle cx="0" cy="0" r={kind === "chandelier" ? ".35" : ".4"} />
      <Circle className="op-light" cx="0" cy="0" r={kind === "recessed_light" ? ".24" : ".13"} />
      {kind === "chandelier" && Array.from({ length: 6 }, (_, index) => {
        const angle = index / 6 * Math.PI * 2; const x = Math.cos(angle) * .47; const y = Math.sin(angle) * .47;
        return <g key={index}><Line x1={Math.cos(angle) * .2} y1={Math.sin(angle) * .2} x2={x} y2={y} /><Circle cx={x} cy={y} r=".045" /></g>;
      })}
    </>;
  }
  if (kind === "wall_sconce") return <><Rect x="-.5" y="-.5" width="1" height="1" rx=".025" /><Circle className="op-light" cx="0" cy="0" r=".25" /></>;

  // OpenPlan3D uses this same rounded-rectangle fallback for catalogue items without a custom 2D symbol.
  return <Rect x="-.5" y="-.5" width="1" height="1" rx=".025" />;
}
