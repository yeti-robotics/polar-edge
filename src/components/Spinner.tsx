import { useEffect, useState } from "react";

/** A small ring for real network waits. It carries a label for screen readers. */
export function Spinner({ size = 14, label = "Working" }: { size?: number; label?: string }) {
  return <span className="spinner" style={{ width: size, height: size }} role="status" aria-label={label} />;
}

/**
 * A flag that doesn't flicker: true only after `showAfterMs` of being on, and
 * then for at least `minShowMs`. Quick polls never flash the indicator.
 */
export function useDelayedFlag(on: boolean, showAfterMs = 600, minShowMs = 700): boolean {
  const [shown, setShown] = useState(false);
  const [since, setSince] = useState(0);
  useEffect(() => {
    if (on && !shown) {
      const t = setTimeout(() => {
        setShown(true);
        setSince(Date.now());
      }, showAfterMs);
      return () => clearTimeout(t);
    }
    if (!on && shown) {
      const t = setTimeout(() => setShown(false), Math.max(0, minShowMs - (Date.now() - since)));
      return () => clearTimeout(t);
    }
  }, [on, shown, since, showAfterMs, minShowMs]);
  return shown;
}
