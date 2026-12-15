/** Turn on the first `n` of a swatch strip's seven segments; CSS staggers the fill. */
export function fill(strip: HTMLElement, n: number) {
  strip.querySelectorAll("i").forEach((seg, i) => {
    seg.classList.toggle("on", i < n);
  });
  if (strip.hasAttribute("aria-valuenow")) strip.setAttribute("aria-valuenow", String(n));
}
