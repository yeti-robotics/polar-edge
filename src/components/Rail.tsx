import { Bot, FolderOpen, Settings, CloudUpload } from "lucide-react";
import { Mark, YetiLogoSlot } from "./Brand";

export type View = "logs" | "robot" | "queue" | "settings";

const items: { id: View; label: string; icon: typeof Bot; key: string }[] = [
  { id: "logs", label: "Logs", icon: FolderOpen, key: "1" },
  { id: "robot", label: "Robot", icon: Bot, key: "2" },
  { id: "queue", label: "Queue", icon: CloudUpload, key: "3" },
  { id: "settings", label: "Settings", icon: Settings, key: "4" },
];

export function Rail({ view, onView, queueCount, robotNew, demo }: { view: View; onView: (v: View) => void; queueCount: number; robotNew: number; demo: boolean }) {
  return (
    <nav className="rail" aria-label="Main">
      <div className="rail__brand">
        <Mark />
        <span className="rail__name">Flash Freeze</span>
      </div>
      <div className="rail__nav">
        {items.map(({ id, label, icon: Icon, key }) => {
          const count = id === "queue" ? queueCount : id === "robot" ? robotNew : 0;
          return (
            <button
              key={id}
              className="rail__item"
              aria-current={view === id ? "page" : undefined}
              onClick={() => onView(id)}
              title={`${label} (Ctrl+${key})`}
            >
              <Icon size={18} aria-hidden="true" />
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
        {demo && <span className="rail__demo">Demo mode. Nothing leaves this computer.</span>}
        <YetiLogoSlot />
      </div>
    </nav>
  );
}
