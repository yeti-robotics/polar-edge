import { Bot, CloudUpload, FolderOpen, Settings } from "lucide-react";
import { Logo } from "./Brand";

export type View = "logs" | "robot" | "queue" | "settings";

const items: { id: View; label: string; icon: typeof Bot; key: string }[] = [
  { id: "logs", label: "Logs", icon: FolderOpen, key: "1" },
  { id: "robot", label: "Robot", icon: Bot, key: "2" },
  { id: "queue", label: "Queue", icon: CloudUpload, key: "3" },
  { id: "settings", label: "Settings", icon: Settings, key: "4" },
];

export function Rail({
  view,
  onView,
  queueCount,
  robotNew,
  demo,
  version,
  who,
}: {
  view: View;
  onView: (v: View) => void;
  queueCount: number;
  robotNew: number;
  demo: boolean;
  version: string;
  who: string | null;
}) {
  return (
    <nav className="rail" aria-label="Main">
      <Logo />
      <div className="rail__product">
        Flash Freeze <span className="rail__version">{version}</span>
      </div>
      <div className="rail__nav">
        {items.map(({ id, label, icon: Icon, key }) => {
          const count = id === "queue" ? queueCount : id === "robot" ? robotNew : 0;
          return (
            <button key={id} className="rail__item" aria-current={view === id ? "page" : undefined} onClick={() => onView(id)} title={`${label} (Ctrl+${key})`}>
              <Icon size={18} strokeWidth={2} aria-hidden="true" />
              {label}
              {count > 0 && (
                <span className="rail__count" aria-label={id === "queue" ? `${count} in the queue` : `${count} new on the robot`}>
                  {count}
                </span>
              )}
            </button>
          );
        })}
      </div>
      <div className="rail__foot">
        {who && <span className="rail__who">{who}</span>}
        <span className="faint">{demo ? "Demo mode. Nothing leaves this computer." : "FRC Team 3506"}</span>
      </div>
    </nav>
  );
}
