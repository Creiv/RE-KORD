/**
 * What a fullscreen stage that is not a dialog (visualizer, karaoke, Nebula)
 * holds while it is open: Escape and the hardware Back both close it, and the
 * page underneath does not scroll. A phone has no Escape key and no close
 * button on the stage, so without the Back layer Back changed section instead.
 */

import { pushBackLayer } from "./backStack";

/** Call when the stage opens; the returned release goes in the effect's cleanup. */
export function holdFullscreen(close: () => void): () => void {
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape") close();
  };
  window.addEventListener("keydown", onKey);
  const prevOverflow = document.body.style.overflow;
  document.body.style.overflow = "hidden";
  const releaseBack = pushBackLayer(close);
  return () => {
    window.removeEventListener("keydown", onKey);
    document.body.style.overflow = prevOverflow;
    releaseBack();
  };
}
