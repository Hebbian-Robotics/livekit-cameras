import { writeFile } from "node:fs/promises";
import QRCode from "qrcode";
import { createInviteUrl } from "./invite.js";

const cameraPageUrl = await createInviteUrl("camera");
await writeFile(
  "invite.svg",
  await QRCode.toString(cameraPageUrl, { type: "svg" }),
);
console.log(cameraPageUrl);
console.log(
  "QR code saved to invite.svg. Treat both the link and QR code as secrets.",
);
