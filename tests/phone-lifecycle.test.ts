import { expect, test } from "vitest";
import { createActor } from "xstate";
import { phoneCameraMachine } from "../src/phone-camera-machine.js";

test("the camera machine ignores PUBLISHED while stopped and accepts it after restart", () => {
  let sessionStopped = false;
  const camera = createActor(phoneCameraMachine, {
    input: {
      start: async () => {},
      stop: () => {
        sessionStopped = true;
      },
    },
  }).start();
  function startPublishing() {
    camera.send({ type: "START" });
    camera.send({ type: "CAPTURED" });
    camera.send({ type: "PREPARED" });
    camera.send({ type: "CONNECTED" });
  }

  startPublishing();
  expect(sessionStopped).toBe(false);
  camera.send({ type: "STOP" });
  expect(sessionStopped).toBe(true);
  expect(camera.getSnapshot().matches("idle")).toBe(true);
  camera.send({ type: "PUBLISHED" });
  expect(camera.getSnapshot().matches("idle")).toBe(true);

  startPublishing();
  camera.send({ type: "PUBLISHED" });
  expect(camera.getSnapshot().matches({ active: "streaming" })).toBe(true);
  camera.stop();
});
