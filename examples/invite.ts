import { randomUUID } from "node:crypto";
import { AccessToken, TrackSource } from "livekit-server-sdk";
import { liveKitServerUrl } from "../src/livekit-url.js";

function requiredEnvironmentVariable(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`Set ${name} before generating an invite.`);
  return value;
}

export async function createInviteUrl(
  role: "camera" | "viewer",
): Promise<string> {
  const identity =
    role === "camera"
      ? (process.env["CAMERA_IDENTITY"] ?? "browser_camera")
      : (process.env["VIEWER_IDENTITY"] ?? `viewer-${randomUUID()}`);
  const accessToken = new AccessToken(
    requiredEnvironmentVariable("LIVEKIT_API_KEY"),
    requiredEnvironmentVariable("LIVEKIT_API_SECRET"),
    { identity, ttl: "1h" },
  );
  accessToken.addGrant({
    roomJoin: true,
    room: requiredEnvironmentVariable("LIVEKIT_ROOM"),
    canPublish: role === "camera",
    ...(role === "camera" && { canPublishSources: [TrackSource.CAMERA] }),
    canSubscribe: role === "viewer",
    canPublishData: false,
  });
  const pageUrl = new URL(
    process.env["CAMERA_PAGE_URL"] ??
      "https://hebbian-robotics.github.io/livekit-cameras/",
  );
  pageUrl.hash = new URLSearchParams({
    ...(role === "viewer" && { view: "room" }),
    url: liveKitServerUrl(requiredEnvironmentVariable("LIVEKIT_URL")).href,
    token: await accessToken.toJwt(),
  }).toString();
  return pageUrl.href;
}
