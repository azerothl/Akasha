import { FusionIcon } from "./FusionMark";

/** The landscape is bundled locally and never requests external images. */
export function FusionCover({ folder }: { folder?: string }) {
  return (
    <div aria-hidden="true" className="fusion-cover">
      {folder && <div><FusionIcon name="folder" /><span>{folder}</span></div>}
    </div>
  );
}
