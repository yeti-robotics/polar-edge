import { useCallback, useEffect, useState } from "react";
import { api, Conflict, errorText, on } from "../api";
import type { ToastApi } from "./Toasts";

export function ConflictReview({ toasts }: { toasts: ToastApi }) {
  const [items, setItems] = useState<Conflict[]>([]);
  const [review, setReview] = useState(false);
  const load = useCallback(() => {
    api
      .conflicts()
      .then(setItems)
      .catch((e) => toasts.error(errorText(e)));
  }, [toasts.error]);
  useEffect(() => {
    load();
    const un = on("catalog-changed", load);
    return () => void un.then((f) => f());
  }, [load]);
  if (!items.length) return null;
  return (
    <div className="banner" role="alert" style={{ display: "block", maxHeight: "40vh", overflow: "auto" }}>
      {items.length} conflicting edits.{" "}
      <button className="link" onClick={() => setReview(!review)}>
        {review ? "Hide choices" : "Review changes"}
      </button>
      {review &&
        items.map((c) => (
          <section key={c.entity + c.field}>
            <strong>
              {c.name} / {c.field}
            </strong>
            {c.versions.map((v) => (
              <p key={v.revision} style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>
                <button
                  className="btn btn--small"
                  onClick={() =>
                    api.resolve(c, v.revision).catch((e) => {
                      toasts.error(errorText(e));
                      load();
                    })
                  }
                >
                  Keep {v.author}’s version
                </button>{" "}
                {v.value || "(cleared)"}
              </p>
            ))}
          </section>
        ))}
    </div>
  );
}
