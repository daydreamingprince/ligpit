import './qrKeep.css';

/** Quiet link beside Remove…, only for a waiting picture whose code check found a code. */
export function QrKeepButton({ onKeep }: { onKeep: () => void }) {
  return (
    <button
      type="button"
      className="remove-ask qr-keep-ask"
      data-keep-qr
      data-keep-focus
      title="Put it in QR codes"
      onClick={(event) => {
        if (event.detail < 2) onKeep();
      }}
    >
      Put it in QR codes
    </button>
  );
}
