import { UnsecuredJWT } from "jose";
import { expect, test } from "vitest";
import { readRoomSettings, viewAfterSetup } from "../src/room-connection.js";

const serverUrl = "wss://example.livekit.cloud";
function participantToken(canPublish: boolean, canSubscribe: boolean) {
  return new UnsecuredJWT({
    sub: "participant",
    video: { canPublish, canSubscribe },
  }).encode();
}

test("manual setup prefers Stream for camera publishers, including dual-purpose tokens", () => {
  for (const canSubscribe of [false, true]) {
    const settings = readRoomSettings(
      serverUrl,
      participantToken(true, canSubscribe),
    );
    expect(viewAfterSetup(settings)).toBe("publish");
  }
});

test("a token restricted to non-camera sources opens the Room viewer", () => {
  const screenshareOnly = new UnsecuredJWT({
    sub: "participant",
    video: { canPublish: true, canPublishSources: ["screen_share"] },
  }).encode();
  const camera = new UnsecuredJWT({
    sub: "participant",
    video: { canPublish: true, canPublishSources: ["camera"] },
  }).encode();
  expect(viewAfterSetup(readRoomSettings(serverUrl, screenshareOnly))).toBe(
    "room",
  );
  expect(viewAfterSetup(readRoomSettings(serverUrl, camera))).toBe("publish");
});

test("manual setup requires a usable grant and opens Room viewer for subscribers", () => {
  const restricted = participantToken(false, false);
  const subscriber = participantToken(false, true);
  expect(() => viewAfterSetup(readRoomSettings(serverUrl, restricted))).toThrow(
    /publish camera video or subscribe/,
  );
  expect(viewAfterSetup(readRoomSettings(serverUrl, subscriber))).toBe("room");
  expect(
    viewAfterSetup(readRoomSettings(serverUrl, restricted, subscriber)),
  ).toBe("room");
});
