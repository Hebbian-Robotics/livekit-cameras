import { UnsecuredJWT } from "jose";
import { expect, test } from "vitest";
import { readRoomSettings } from "../src/room-connection.js";

const connectionToken = new UnsecuredJWT({ sub: "camera" }).encode();

test("room setup preserves secure and loopback server addresses", () => {
  for (const [address, expectedUrl] of [
    ["wss://example.livekit.cloud", "wss://example.livekit.cloud/"],
    ["ws://127.0.0.1:7880", "ws://127.0.0.1:7880/"],
    ["ws://localhost:7880/camera", "ws://localhost:7880/camera"],
    ["ws://[::1]:7880", "ws://[::1]:7880/"],
  ] as const) {
    expect(readRoomSettings(address, connectionToken).serverUrl).toBe(
      expectedUrl,
    );
  }
});

test("room setup rejects remote ws, unsupported schemes and malformed URLs", () => {
  for (const address of [
    "ws://example.com",
    "ws://localhost.example.com",
    "http://127.0.0.1:7880",
    "invalid",
  ]) {
    expect(() => readRoomSettings(address, connectionToken)).toThrow();
  }
});
