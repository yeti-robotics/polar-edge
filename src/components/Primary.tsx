import { ButtonHTMLAttributes, ReactNode } from "react";
import { ArrowRight } from "lucide-react";

/** The primary action: YETI Blue with the guide's arrow box on the right. */
export function Primary({ children, small, icon, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { small?: boolean; icon?: ReactNode }) {
  return (
    <button {...rest} className={`btn btn--primary ${small ? "btn--small" : ""} ${rest.className ?? ""}`}>
      {children}
      <span className="btn__arrow" aria-hidden="true">
        {icon ?? <ArrowRight size={small ? 16 : 18} strokeWidth={2.25} />}
      </span>
    </button>
  );
}
