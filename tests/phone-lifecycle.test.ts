import { expect, test } from "vitest";
import { createActor } from "xstate";
import { phoneCameraMachine } from "../src/phone-camera-machine.js";

test("only the current camera session can finish publishing", () => {
  let stoppedSessions = 0;
  let finishPublishing!: () => void;
  const camera = createActor(phoneCameraMachine, {
    input: {
      start: (send) => {
        send({ type: "CAPTURED" });
        send({ type: "PREPARED" });
        send({ type: "CONNECTED" });
        finishPublishing = () => send({ type: "PUBLISHED" });
        return () => {
          stoppedSessions++;
        };
      },
    },
  }).start();

  camera.send({ type: "START" });
  const finishOldSession = finishPublishing;
  expect(stoppedSessions).toBe(0);
  camera.send({ type: "STOP" });
  expect(stoppedSessions).toBe(1);
  finishOldSession();
  expect(camera.getSnapshot().matches("idle")).toBe(true);

  camera.send({ type: "START" });
  finishOldSession();
  expect(camera.getSnapshot().matches({ active: "starting" })).toBe(true);
  finishPublishing();
  expect(camera.getSnapshot().matches({ active: "streaming" })).toBe(true);
  camera.stop();
  expect(stoppedSessions).toBe(2);
});
