import type { PairingRequest } from "../types";

type Session = Pick<PairingRequest, "sessionId" | "direction" | "code">;

// The session ID is derived from the first 128 bits of the Noise transcript.
// Bind the role too, so scanning our own screenshot cannot confirm the peer.
export function pairingQr(session: Session) {
  return `neloa-pair-v1:${session.direction}:${session.sessionId}:${session.code}`;
}

export function matchesPairingQr(session: Session, data: string) {
  return data === pairingQr({
    ...session,
    direction: session.direction === "incoming" ? "outgoing" : "incoming",
  });
}

export async function readPairingQr(file: File): Promise<string | undefined> {
  if (file.size > 16 * 1024 * 1024) throw new Error("图片超过 16 MiB，请裁剪后重试");
  const { default: decode } = await import("jsqr");
  const image = await createImageBitmap(file);
  try {
    const scale = Math.min(1, 1280 / Math.max(image.width, image.height));
    const canvas = document.createElement("canvas");
    const width = canvas.width = Math.max(1, Math.round(image.width * scale));
    const height = canvas.height = Math.max(1, Math.round(image.height * scale));
    const context = canvas.getContext("2d");
    if (!context) return;
    context.drawImage(image, 0, 0, width, height);
    return decode(context.getImageData(0, 0, width, height).data, width, height)?.data;
  } finally {
    image.close();
  }
}
