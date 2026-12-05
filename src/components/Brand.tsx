// The YETI logo and mascot, from the files supplied in the branding guidelines
// (exported from Figma into assets/brand/). Used as-is: scaled, never redrawn,
// recolored, or stretched. The file has no white version, so on dark themes the
// logo sits on a white plate (see .logo and --logo-plate in the styles).
import logoUrl from "../../assets/brand/yeti-logo.png";
import mascotUrl from "../../assets/brand/yeti-mascot.png";

export function Logo({ className = "" }: { className?: string }) {
  return (
    <span className={`logo ${className}`}>
      <img src={logoUrl} alt="YETI 3506" draggable={false} />
    </span>
  );
}

/** The mascot alone, for first run and empty states. Decorative: the text says what matters. */
export function Mascot({ className = "empty__mascot" }: { className?: string }) {
  return <img className={className} src={mascotUrl} alt="" aria-hidden="true" draggable={false} />;
}
