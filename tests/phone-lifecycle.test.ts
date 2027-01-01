import { expect, test } from "vitest";
import { createActor } from "xstate";
import { phoneCameraMachine } from "../src/phone-camera-machine.js";

test("only the current camera session can finish publishing", () => {
  let sessionActive = false;
  let finishPublishing!: () => void;
  const camera = createActor(phoneCameraMachine, {
    input: {
      start: (send) => {
        sessionActive = true;
        finishPublishing = () => send({ type: "PUBLISHED" });
        return () => {
          sessionActive = false;
        };
      },
    },
  }).start();

  camera.send({ type: "START" });
  const finishOldSession = finishPublishing;
  camera.send({ type: "STOP" });
  expect(sessionActive).toBe(false);
  finishOldSession();
  expect(camera.getSnapshot().matches("idle")).toBe(true);

  camera.send({ type: "START" });
  finishOldSession();
  expect(camera.getSnapshot().matches({ active: "starting" })).toBe(true);
  finishPublishing();
  expect(camera.getSnapshot().matches({ active: "streaming" })).toBe(true);
  expect(sessionActive).toBe(true);
  camera.stop();
  expect(sessionActive).toBe(false);
});
