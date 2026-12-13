import { fromCallback, setup } from "xstate";

export type CameraSessionEvent =
  | { type: "FAIL" }
  | { type: "CAPTURED" }
  | { type: "PREPARED" }
  | { type: "CONNECTED" }
  | { type: "PUBLISHED" };

type SessionInput = {
  start: (send: (event: CameraSessionEvent) => void) => () => void;
};

/** Each entry into active owns one session, including its pending startup. */
export const phoneCameraMachine = setup({
  types: {} as {
    input: SessionInput;
    context: SessionInput;
    events: { type: "START" } | { type: "STOP" } | CameraSessionEvent;
  },
  actors: {
    cameraSession: fromCallback<{ type: "STOP" }, SessionInput>(
      ({ input, sendBack }) => input.start(sendBack),
    ),
  },
}).createMachine({
  id: "phone-camera",
  initial: "idle",
  context: ({ input }) => input,
  states: {
    idle: { on: { START: "active" } },
    active: {
      invoke: { src: "cameraSession", input: ({ context }) => context },
      initial: "starting",
      on: { STOP: "idle", FAIL: "idle" },
      states: {
        starting: {
          initial: "capture",
          states: {
            capture: { on: { CAPTURED: "prepare" } },
            prepare: { on: { PREPARED: "connect" } },
            connect: { on: { CONNECTED: "publish" } },
            publish: { on: { PUBLISHED: "#phone-camera.active.streaming" } },
          },
        },
        streaming: {},
      },
    },
  },
});
