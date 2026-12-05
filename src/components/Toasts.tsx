import { useMemo, useState } from "react";
import { TriangleAlert, Check, Info } from "lucide-react";

type Kind = "info" | "done" | "error";
interface Toast {
  id: number;
  kind: Kind;
  text: string;
  action?: { label: string; run: () => void };
}

export interface ToastApi {
  list: Toast[];
  info: (t: string, action?: Toast["action"]) => void;
  done: (t: string) => void;
  error: (t: string) => void;
  dismiss: (id: number) => void;
}

let nextId = 1;

export function useToasts(): ToastApi {
  const [list, setList] = useState<Toast[]>([]);
  const api = useMemo(() => {
    const push = (kind: Kind, text: string, action?: Toast["action"]) => {
      const id = nextId++;
      setList((l) => [...l.slice(-3), { id, kind, text, action }]);
      setTimeout(() => setList((l) => l.filter((t) => t.id !== id)), kind === "error" || action ? 10000 : 5000);
    };
    return {
      info: (t: string, action?: Toast["action"]) => push("info", t, action),
      done: (t: string) => push("done", t),
      error: (t: string) => push("error", t),
      dismiss: (id: number) => setList((l) => l.filter((t) => t.id !== id)),
    };
  }, []);
  return useMemo(() => ({ ...api, list }), [api, list]);
}

const icons = { info: Info, done: Check, error: TriangleAlert };

export function Toasts({ state }: { state: ToastApi }) {
  return (
    <div className="toasts" role="status" aria-live="polite">
      {state.list.map((t) => {
        const Icon = icons[t.kind];
        return (
          <div key={t.id} className={`toast edge toast--${t.kind}`} onClick={() => state.dismiss(t.id)}>
            <Icon size={16} aria-hidden="true" />
            <span>{t.text}</span>
            {t.action && (
              <button
                className="toast__action"
                onClick={(e) => {
                  e.stopPropagation();
                  t.action!.run();
                  state.dismiss(t.id);
                }}
              >
                {t.action.label}
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}
