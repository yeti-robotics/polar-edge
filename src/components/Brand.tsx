// The Flash Freeze product mark (an ice facet, drawn here: it is the app's own
// mark, not the YETI logo) and the YETI logo slot.
//
// The YETI mascot and wordmark files belong in assets/brand/ (SPEC.md 12.4).
// They were not supplied, so the slot shows a plain text placeholder. Never
// redraw the mascot or wordmark here; drop the supplied white SVG in instead.

export function Mark({ size = 24 }: { size?: number }) {
  return (
    <svg className="rail__mark" width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <polygon points="12,1 21,7 12,12" fill="#8ACCEF" />
      <polygon points="12,1 12,12 3,7" fill="#54B6E5" />
      <polygon points="3,7 12,12 3,17" fill="#2599D2" />
      <polygon points="21,7 21,17 12,12" fill="#54B6E5" />
      <polygon points="3,17 12,12 12,23" fill="#54B6E5" />
      <polygon points="12,12 21,17 12,23" fill="#8ACCEF" />
    </svg>
  );
}

/** Placeholder for the white YETI 3506 wordmark. Text only, per the spec. */
export function YetiLogoSlot() {
  return (
    <span className="brand-placeholder" title="YETI logo placeholder: add the supplied white wordmark to assets/brand/">
      YETI 3506
      <small>Logo file pending</small>
    </span>
  );
}
