/** Formats this phone does not play, for the rows: some are found out while playing. */
import { isUnplayableHere, markNeedsTranscode } from "../config";

let found = $state(0);

export const unplayable = {
  has(relPath: string): boolean {
    void found;
    return isUnplayableHere(relPath);
  },
  note(relPath: string) {
    if (markNeedsTranscode(relPath)) found += 1;
  },
};
