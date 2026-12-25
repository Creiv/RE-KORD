/** Folders and answers of the system in the words of who owns the phone. */
import { t } from "../i18n.svelte";
import type { FolderPlace, Picked } from "./phoneStorage";

/** "Music", or "Tutta la memoria" for the top of it. */
export function folderName(place: FolderPlace): string {
  return place.folder || t(place.place === "phone" ? "lite.folder.wholePhone" : "lite.folder.wholeCard");
}

/** "Memoria del telefono", or the name of the card. */
export function placeName(place: FolderPlace): string {
  return place.place === "phone" ? t("lite.folder.phone") : place.label || t("lite.folder.card");
}

/** Why nothing was picked; empty when the person just went back. */
export function pickedProblem(picked: Picked | null): string {
  if (!picked || "path" in picked) return "";
  if (picked.error === "not_local") return t("lite.folder.notLocal");
  if (picked.error === "not_there") return t("lite.folder.cardOut");
  if (picked.error === "no_picker") return t("lite.folder.noPicker");
  return "";
}
