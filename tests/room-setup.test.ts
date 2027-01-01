import { UnsecuredJWT } from "jose";
import { expect, test } from "vitest";
import {
  createRoomConnectionClaims,
  readRoomSettings,
  viewAfterSetup,
} from "../src/room-connection.js";

const serverUrl = "wss://example.livekit.cloud";
function participantToken(video: {
  canPublish: boolean;
  canSubscribe?: boolean;
  canPublishSources?: readonly string[];
}) {
  return new UnsecuredJWT({ sub: "participant", video }).encode();
}

test("setup permits unencrypted WebSockets only on loopback", () => {
  const token = participantToken({ canPublish: true });
  for (const address of [
    "wss://example.livekit.cloud/camera",
    "ws://127.0.0.1:7880/",
    "ws://localhost:7880/camera",
    "ws://[::1]:7880/",
  ]) {
    expect(readRoomSettings(address, token).serverUrl).toBe(address);
  }
  for (const address of [
    "ws://example.com",
    "ws://localhost.example.com",
    "http://127.0.0.1:7880",
  ]) {
    expect(() => readRoomSettings(address, token)).toThrow(/wss:/);
  }
});

test("equivalent server addresses cannot claim the same participant twice", () => {
  const claim = createRoomConnectionClaims();
  const token = participantToken({ canPublish: true });
  const release = claim(readRoomSettings(serverUrl, token));
  const sameParticipant = readRoomSettings(`${serverUrl}/`, token);
  expect(claim(sameParticipant)).toBeUndefined();
  release?.();
  expect(claim(sameParticipant)).toBeDefined();
});

test("setup prefers Stream when the token allows camera publication", () => {
  for (const [grants, expectedView] of [
    [{ canPublish: true, canSubscribe: false }, "publish"],
    [{ canPublish: true, canSubscribe: true }, "publish"],
    [{ canPublish: true, canPublishSources: ["camera"] }, "publish"],
    [{ canPublish: true, canPublishSources: ["screen_share"] }, "room"],
  ] as const) {
    const settings = readRoomSettings(serverUrl, participantToken(grants));
    expect(viewAfterSetup(settings)).toBe(expectedView);
  }
});

test("setup requires a usable grant and accepts a separate viewer token", () => {
  const restricted = participantToken({
    canPublish: false,
    canSubscribe: false,
  });
  const subscriber = participantToken({
    canPublish: false,
    canSubscribe: true,
  });
  expect(() => viewAfterSetup(readRoomSettings(serverUrl, restricted))).toThrow(
    /publish camera video or subscribe/,
  );
  expect(viewAfterSetup(readRoomSettings(serverUrl, subscriber))).toBe("room");
  expect(
    viewAfterSetup(readRoomSettings(serverUrl, restricted, subscriber)),
  ).toBe("room");
});
