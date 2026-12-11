// The signature: the guideline's seven-step YETI Blue swatch, deepest to
// lightest, used as a progress bar. Full segments take their palette color;
// the segment in progress fills with a clip. Freezing fills each step in turn.

export function Swatch({ value, label }: { value: number; label?: string }) {
  const v = Math.max(0, Math.min(1, value)) * 7;
  const full = Math.floor(v);
  const part = v - full;
  return (
    <div className="swatch" role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round((v / 7) * 100)}>
      {Array.from({ length: 7 }, (_, i) => {
        if (i < full) return <i key={i} className="on" />;
        if (i === full && part > 0) return <i key={i} className="part" style={{ ["--p" as string]: `${Math.round(part * 100)}%` }} />;
        return <i key={i} />;
      })}
    </div>
  );
}
