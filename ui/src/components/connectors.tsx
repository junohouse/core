/** Physical connectors lucide doesn't draw — a real jack instead of a symbol for the signal it
 *  carries. Their own file, apart from wherever first wanted one, so a second place that needs
 *  to say "this is HDMI" or "this is serial" reaches for one of these instead of drawing its
 *  own. Every glyph takes the same `{ size, className }` shape a lucide icon does, fill or
 *  stroke `currentColor` by default so `.gicon`-style color rules (dim / on / warn) still apply,
 *  and is sized to its own natural aspect rather than forced square.
 */

/** The HDMI connector itself — the plug body and its row of pins.
 *
 *  Path from Bootstrap Icons' `hdmi` glyph (MIT licensed) rather than hand-drawn: a connector
 *  everybody already recognizes is exactly the case for tracing a real one instead of
 *  approximating it. */
export function HdmiGlyph({ size = 11, className }: { size?: number; className?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" className={className} fill="currentColor">
      <path d="M2.5 7a.5.5 0 0 0 0 1h11a.5.5 0 0 0 0-1z" />
      <path d="M1 5a1 1 0 0 0-1 1v3a1 1 0 0 0 1 1h.293l.707.707a1 1 0 0 0 .707.293h10.586a1 1 0 0 0
                .707-.293l.707-.707H15a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1zm0 1h14v3h-.293a1 1 0 0 0-.707.293
                l-.707.707H2.707L2 9.293A1 1 0 0 0 1.293 9H1z" />
    </svg>
  );
}

/** A DB9: the trapezoid shell and its two staggered rows of pins — 5 over 4, the shape every
 *  RS-232 lead has had since serial ports were the only kind. */
export function SerialGlyph({ size = 11, className }: { size?: number; className?: string }) {
  return (
    <svg width={size} height={size * (16 / 24)} viewBox="0 0 24 16" className={className}
         fill="none">
      <path d="M3 2h18l-2 12H5Z" stroke="currentColor" strokeWidth={1.6} strokeLinejoin="round" />
      {[6, 9, 12, 15, 18].map((x) =>
        <circle key={`t${x}`} cx={x} cy="6" r="0.9" fill="currentColor" />)}
      {[7.5, 10.5, 13.5, 16.5].map((x) =>
        <circle key={`b${x}`} cx={x} cy="10.5" r="0.9" fill="currentColor" />)}
    </svg>
  );
}

/** A TOSLINK cap: the black square with the light behind it. */
export function OpticalGlyph({ size = 11, className }: { size?: number; className?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" className={className} fill="none">
      <rect x="3" y="3" width="18" height="18" rx="2" stroke="currentColor" strokeWidth={1.8} />
      <rect x="9" y="9" width="6" height="6" fill="#ef4444" />
    </svg>
  );
}

/** RCA jacks in whatever colors that bundle is actually molded in — composite's yellow/white/
 *  red, component's green/blue/red, stereo's white/red alone. The one place a glyph outranks
 *  the word: nobody reads "COMPONENT" as fast as they see three colors they already know. */
export function RcaGlyph({ colors, size = 11, className }:
    { colors: string[]; size?: number; className?: string }) {
  const n = colors.length;
  const w = size * (n * 0.85 + 0.3);
  return (
    <svg width={w} height={size} viewBox={`0 0 ${n * 24} 24`} className={className}>
      {colors.map((c, i) => (
        <circle key={i} cx={12 + i * 24} cy="12" r="9.5" fill={c} stroke="#00000030" />
      ))}
    </svg>
  );
}
