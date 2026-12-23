import { RubberStamp } from './RubberStamp';

/** Shown while files are dragged over the window. */
export function DropOverlay({ visible }: { visible: boolean }) {
  if (!visible) return null;
  return (
    <div className="drop">
      <div className="drop-stack">
        <div className="drop-sheet">
          <b>Drop to add to your desk</b>
          <span>Your originals stay where they are.</span>
          <span className="kinds">PDF JPEG PNG WebP TIFF HEIC</span>
        </div>
        <RubberStamp className="over" />
      </div>
    </div>
  );
}
