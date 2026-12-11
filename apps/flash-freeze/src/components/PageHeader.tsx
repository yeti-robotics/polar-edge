import { ReactNode } from "react";

/** The guideline header: left YETI Blue bar, Extra Bold title, full-width rule. */
export function PageHeader({ title, meta, actions }: { title: string; meta?: ReactNode; actions?: ReactNode }) {
  return (
    <header>
      <div className="page-head">
        <h1 className="page-head__title">{title}</h1>
        {meta != null && <span className="page-head__meta">{meta}</span>}
        {actions && <div className="page-head__actions">{actions}</div>}
      </div>
      <div className="page-rule" aria-hidden="true" />
    </header>
  );
}
